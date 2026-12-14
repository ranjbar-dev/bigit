//! Webhook delivery end to end: a real Postgres, the real `SafeClient`, and a local HTTP
//! receiver that the administrator's allowlist lets through.
use super::*;
use bigit_core::webhooks as rules;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const SECRET: &str = "s3cret-token-value";

#[derive(Clone, Debug)]
struct Received {
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

#[derive(Clone)]
struct Receiver {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<Received>>>,
    status: Arc<AtomicU16>,
}

impl Receiver {
    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }
    fn seen(&self) -> Vec<Received> {
        self.seen.lock().unwrap().clone()
    }
    fn answer(&self, status: u16) {
        self.status.store(status, Ordering::SeqCst);
    }
}

/// A minimal HTTP/1.1 server: records each request and answers with the current status,
/// `response_bytes` of body, and (for 3xx) a redirect to `location`.
async fn receiver(status: u16, response_bytes: usize, location: Option<&str>) -> Receiver {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let r = Receiver {
        addr: listener.local_addr().unwrap(),
        seen: Arc::default(),
        status: Arc::new(AtomicU16::new(status)),
    };
    let me = r.clone();
    let location = location.map(str::to_owned);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let me = me.clone();
            let location = location.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let head_end = loop {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
                let mut lines = head.split("\r\n");
                let path = lines
                    .next()
                    .and_then(|l| l.split(' ').nth(1))
                    .unwrap_or_default()
                    .to_owned();
                let headers: HashMap<String, String> = lines
                    .filter_map(|l| l.split_once(':'))
                    .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
                    .collect();
                let length: usize = headers
                    .get("content-length")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                let mut body = buf[head_end..].to_vec();
                while body.len() < length {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    body.extend_from_slice(&chunk[..n]);
                }
                me.seen.lock().unwrap().push(Received {
                    path,
                    headers,
                    body,
                });
                let status = me.status.load(Ordering::SeqCst);
                let extra = match (&location, status) {
                    (Some(l), 300..=399) => format!("location: {l}\r\n"),
                    _ => String::new(),
                };
                let reply = format!(
                    "HTTP/1.1 {status} X\r\n{extra}content-length: {response_bytes}\r\nconnection: close\r\n\r\n{}",
                    "a".repeat(response_bytes)
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    r
}

async fn allow(pool: &PgPool, entries: Value) {
    sqlx::query!(
        "INSERT INTO instance_settings(key,value) VALUES('outbound_requests',jsonb_build_object('allowlist',$1::jsonb))
        ON CONFLICT(key) DO UPDATE SET value=EXCLUDED.value",
        entries
    )
    .execute(pool)
    .await
    .unwrap();
}

async fn hook(
    pool: &PgPool,
    w: &Worker,
    project: i64,
    url: &str,
    events: &[&str],
    owner: i64,
) -> i64 {
    let events: Vec<String> = events.iter().map(|e| (*e).to_owned()).collect();
    let id = sqlx::query_scalar!(
        "INSERT INTO webhooks(scope_type,scope_id,url,events,created_by) VALUES('project',$1,$2,$3,$4) RETURNING id",
        project,
        url,
        &events,
        owner
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let sealed = w
        .key
        .seal_column("webhooks", "secret_enc", id, SECRET.as_bytes())
        .unwrap();
    sqlx::query!("UPDATE webhooks SET secret_enc=$2 WHERE id=$1", id, sealed)
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn drain_hooks(w: &Worker) {
    let kinds = HOOK_KINDS.map(str::to_owned);
    for _ in 0..200 {
        if !w.step("test", &kinds).await.unwrap() {
            return;
        }
    }
    panic!("webhook queue did not drain");
}

/// Make every waiting job due now.
async fn due(pool: &PgPool) {
    sqlx::query!("UPDATE jobs SET run_at=now() WHERE state='queued'")
        .execute(pool)
        .await
        .unwrap();
}

async fn emit_issue(pool: &PgPool, issue: i64, actor: i64) {
    let mut conn = pool.acquire().await.unwrap();
    bigit_db::webhooks::emit_issue(&mut conn, issue, actor, "open", &json!({}))
        .await
        .unwrap();
}

struct Row {
    webhook_id: i64,
    delivery_uuid: String,
    attempt: i32,
    trigger: String,
    status: String,
    response_status: Option<i32>,
    error_class: Option<String>,
}

async fn deliveries(pool: &PgPool) -> Vec<Row> {
    sqlx::query_as!(
        Row,
        r#"SELECT webhook_id,delivery_uuid::text AS "delivery_uuid!",attempt,trigger,status,response_status,error_class
        FROM webhook_deliveries ORDER BY id"#
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

fn hex_hmac(data: &[u8]) -> String {
    rules::hex(&bigit_crypto::hmac_sha256(SECRET.as_bytes(), data).unwrap())
}

#[test]
fn signature_vectors() {
    let body = br#"{"object_kind":"push"}"#;
    assert_eq!(
        hex_hmac(body),
        "73b7fa17fcdcd5483299bf438569cab64520a7a514babf346418d237535b1acb"
    );
    let signed = rules::signed_v2(1_700_000_000, "0b6a3c2e-4f1d-4c8e-9a51-2d7e1f0c9b3a", body);
    assert_eq!(
        hex_hmac(&signed),
        "51a6c1751b5221b03ad370e431a1db64592a005a1d8a2ef175fbd1a461ebf488"
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn signed_delivery_end_to_end(pool: PgPool) {
    let w = world(&pool).await;
    let k = worker(&pool);
    let r = receiver(200, 2, None).await;
    allow(&pool, json!(["127.0.0.1"])).await;
    let h = hook(
        &pool,
        &k,
        w.project,
        &r.url("/hook?x=1"),
        &["issues_events"],
        w.owner,
    )
    .await;
    let target = issue(&pool, &w, w.owner, false).await;
    emit_issue(&pool, target, w.owner).await;
    drain_hooks(&k).await;
    let seen = r.seen();
    assert_eq!(seen.len(), 1);
    let got = &seen[0];
    assert_eq!(got.path, "/hook?x=1");
    let header = |n: &str| got.headers.get(n).cloned().unwrap_or_default();
    assert_eq!(header("content-type"), "application/json");
    assert_eq!(header("x-bigit-event"), "Issue Hook");
    assert_eq!(header("x-bigit-webhook-id"), h.to_string());
    assert!(header("user-agent").starts_with("BiGit-Webhook/"));
    assert!(!got.headers.contains_key("authorization"));
    let uuid = header("x-bigit-delivery");
    assert_eq!(uuid.len(), 36);
    assert_eq!(
        header("x-bigit-signature"),
        format!("sha256={}", hex_hmac(&got.body))
    );
    let ts: i64 = header("x-bigit-timestamp").parse().unwrap();
    assert_eq!(
        header("x-bigit-signature-v2"),
        format!(
            "t={ts},sha256={}",
            hex_hmac(&rules::signed_v2(ts, &uuid, &got.body))
        )
    );
    let body: Value = serde_json::from_slice(&got.body).unwrap();
    assert_eq!(body["object_kind"], "issue");
    assert_eq!(body["object_attributes"]["id"], target);
    assert_eq!(body["project"]["path_with_namespace"], "top/sub/app");
    assert_eq!(body["user"]["email"], "[REDACTED]");
    // The log: one succeeded attempt, signatures and secret redacted.
    let rows = deliveries(&pool).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].status.as_str(), rows[0].response_status),
        ("succeeded", Some(200))
    );
    assert_eq!(rows[0].delivery_uuid, uuid);
    let logged = sqlx::query!(
        "SELECT request_headers,request_body,response_body_excerpt,response_headers FROM webhook_deliveries"
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(logged.request_headers["x-bigit-signature"], "[REDACTED]");
    assert_eq!(logged.request_headers["x-bigit-signature-v2"], "[REDACTED]");
    assert_eq!(logged.request_body.as_bytes(), got.body.as_slice());
    // WH-1: the receiver (127.0.0.1) is reachable only through the allowlist, so its
    // answer is not logged: no body, and only harmless headers.
    assert_eq!(logged.response_body_excerpt, None);
    let headers = logged.response_headers.unwrap();
    let names: Vec<&String> = headers.as_object().unwrap().keys().collect();
    assert!(
        names
            .iter()
            .all(|n| ["content-type", "content-length", "date"]
                .contains(&n.to_ascii_lowercase().as_str())),
        "{names:?}"
    );
    for text in [logged.request_headers.to_string(), logged.request_body] {
        assert!(!text.contains(SECRET));
        assert!(!text.contains(&hex_hmac(&got.body)));
    }
    // A fan-out that runs again (lost lease) does not deliver twice.
    sqlx::query!("UPDATE jobs SET state='queued',attempts=0 WHERE kind='webhook_event'")
        .execute(&pool)
        .await
        .unwrap();
    drain_hooks(&k).await;
    assert_eq!(r.seen().len(), 1);
    assert_eq!(deliveries(&pool).await.len(), 1);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn confidential_events_and_branch_filters(pool: PgPool) {
    let w = world(&pool).await;
    let k = worker(&pool);
    let r = receiver(200, 0, None).await;
    allow(&pool, json!(["127.0.0.1"])).await;
    let open = hook(
        &pool,
        &k,
        w.project,
        &r.url("/open"),
        &["issues_events"],
        w.owner,
    )
    .await;
    let secret = hook(
        &pool,
        &k,
        w.project,
        &r.url("/secret"),
        &["confidential_issues_events"],
        w.owner,
    )
    .await;
    let release = hook(
        &pool,
        &k,
        w.project,
        &r.url("/release"),
        &["push_events"],
        w.owner,
    )
    .await;
    let main = hook(
        &pool,
        &k,
        w.project,
        &r.url("/main"),
        &["push_events"],
        w.owner,
    )
    .await;
    sqlx::query!(
        "UPDATE webhooks SET push_events_branch_filter='release/*' WHERE id=$1",
        release
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE webhooks SET branch_filter_strategy='regex',push_events_branch_filter='^(main|dev)$' WHERE id=$1",
        main
    )
    .execute(&pool)
    .await
    .unwrap();
    let hidden = issue(&pool, &w, w.owner, true).await;
    emit_issue(&pool, hidden, w.owner).await;
    drain_hooks(&k).await;
    let ids: Vec<i64> = deliveries(&pool)
        .await
        .iter()
        .map(|d| d.webhook_id)
        .collect();
    assert_eq!(ids, vec![secret]);
    let visible = issue(&pool, &w, w.owner, false).await;
    emit_issue(&pool, visible, w.owner).await;
    drain_hooks(&k).await;
    let ids: Vec<i64> = deliveries(&pool)
        .await
        .iter()
        .map(|d| d.webhook_id)
        .collect();
    assert_eq!(ids, vec![secret, open]);
    let push = |r: &str| json!({"actor_id": w.owner, "push": {"object_kind": "push", "ref": r, "commits": []}});
    for r in [
        "refs/heads/main",
        "refs/heads/release/1.0",
        "refs/heads/feature",
    ] {
        let mut conn = pool.acquire().await.unwrap();
        bigit_db::webhooks::emit(&mut conn, w.project, "push_events", push(r))
            .await
            .unwrap();
    }
    drain_hooks(&k).await;
    let ids: Vec<i64> = deliveries(&pool)
        .await
        .iter()
        .map(|d| d.webhook_id)
        .collect();
    assert_eq!(ids, vec![secret, open, main, release]);
    let paths: Vec<String> = r.seen().into_iter().map(|s| s.path).collect();
    assert_eq!(paths, vec!["/secret", "/open", "/main", "/release"]);
    let pushed: Value = serde_json::from_slice(&r.seen()[2].body).unwrap();
    assert_eq!(pushed["ref"], "refs/heads/main");
    assert_eq!(pushed["user_email"], "[REDACTED]");
    assert_eq!(pushed["project"]["id"], w.project);
}

async fn failures(pool: &PgPool, hook: i64) -> (i32, bool) {
    let r = sqlx::query!(
        r#"SELECT recent_failures,coalesce(disabled_until>now(),false) AS "paused!" FROM webhooks WHERE id=$1"#,
        hook
    )
    .fetch_one(pool)
    .await
    .unwrap();
    (r.recent_failures, r.paused)
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn retries_back_off_then_the_hook_is_disabled(pool: PgPool) {
    let w = world(&pool).await;
    let k = worker(&pool);
    let r = receiver(500, 10, None).await;
    allow(&pool, json!(["127.0.0.1"])).await;
    let h = hook(
        &pool,
        &k,
        w.project,
        &r.url("/flaky"),
        &["issues_events"],
        w.owner,
    )
    .await;
    let target = issue(&pool, &w, w.owner, false).await;
    emit_issue(&pool, target, w.owner).await;
    drain_hooks(&k).await;
    for (attempt, delay) in [(2, 60.0), (3, 600.0), (4, 3600.0)] {
        let next = sqlx::query_scalar!(
            r#"SELECT extract(epoch FROM j.run_at-now())::float8 AS "s!" FROM jobs j
            JOIN webhook_deliveries d ON d.id=(j.payload->>'delivery_id')::bigint
            WHERE j.kind='deliver_webhook' AND j.state='queued' AND d.attempt=$1"#,
            attempt
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            (delay - 5.0..=delay).contains(&next),
            "attempt {attempt} in {next}s"
        );
        due(&pool).await;
        drain_hooks(&k).await;
    }
    let rows = deliveries(&pool).await;
    assert_eq!(
        rows.iter().map(|d| d.attempt).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    assert_eq!(
        rows.iter().map(|d| d.trigger.as_str()).collect::<Vec<_>>(),
        vec!["event", "retry", "retry", "retry"]
    );
    assert!(
        rows.iter()
            .all(|d| d.delivery_uuid == rows[0].delivery_uuid)
    );
    assert!(
        rows.iter()
            .all(|d| d.error_class.as_deref() == Some("http_status")
                && d.response_status == Some(500))
    );
    assert_eq!(r.seen().len(), 4);
    assert!(
        r.seen()
            .iter()
            .all(|s| s.headers["x-bigit-delivery"] == rows[0].delivery_uuid)
    );
    // Four consecutive failures pause the hook (GitLab: one minute, doubling).
    assert_eq!(failures(&pool, h).await, (4, true));
    assert_eq!(rules::alert_status(4, true), "temporarily_disabled");
    // Paused hooks are skipped by the fan-out.
    emit_issue(&pool, target, w.owner).await;
    drain_hooks(&k).await;
    assert_eq!(deliveries(&pool).await.len(), 4);
    // Client errors are not retried.
    sqlx::query!(
        "UPDATE webhooks SET recent_failures=0,disabled_until=NULL WHERE id=$1",
        h
    )
    .execute(&pool)
    .await
    .unwrap();
    r.answer(404);
    emit_issue(&pool, target, w.owner).await;
    drain_hooks(&k).await;
    due(&pool).await;
    drain_hooks(&k).await;
    assert_eq!(deliveries(&pool).await.len(), 5);
    assert_eq!(failures(&pool, h).await, (1, false));
    // The fortieth failure disables the hook until it is saved or tested.
    sqlx::query!("UPDATE webhooks SET recent_failures=39 WHERE id=$1", h)
        .execute(&pool)
        .await
        .unwrap();
    r.answer(500);
    emit_issue(&pool, target, w.owner).await;
    drain_hooks(&k).await;
    let (n, _) = failures(&pool, h).await;
    assert_eq!(n, 40);
    assert_eq!(rules::alert_status(n, false), "disabled");
    // Its pending retry is skipped, not sent.
    sqlx::query!("UPDATE webhooks SET disabled_until=NULL WHERE id=$1", h)
        .execute(&pool)
        .await
        .unwrap();
    due(&pool).await;
    drain_hooks(&k).await;
    let rows = deliveries(&pool).await;
    assert_eq!(
        rows.last().unwrap().error_class.as_deref(),
        Some("hook_disabled")
    );
    let sent = r.seen().len();
    // A successful test re-enables it.
    r.answer(204);
    let body = r#"{"object_kind":"issue"}"#;
    let mut tx = pool.begin().await.unwrap();
    bigit_db::webhooks::queue_delivery(
        &mut tx,
        &bigit_db::webhooks::NewDelivery {
            webhook_id: h,
            delivery_uuid: "0b6a3c2e-4f1d-4c8e-9a51-2d7e1f0c9b3a",
            event: "issues_events",
            trigger: "test",
            attempt: 1,
            source_job_id: None,
            url: &r.url("/flaky"),
            body,
            delay: 0,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    drain_hooks(&k).await;
    assert_eq!(r.seen().len(), sent + 1);
    assert_eq!(failures(&pool, h).await, (0, false));
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn ssrf_destinations_are_blocked(pool: PgPool) {
    let w = world(&pool).await;
    let k = worker(&pool);
    let r = receiver(200, 0, None).await;
    // Nothing allowlisted: loopback, link-local metadata, localhost and plain HTTP to a
    // name all fail before any byte is sent, and are not retried.
    let blocked = [
        hook(
            &pool,
            &k,
            w.project,
            &r.url("/direct"),
            &["issues_events"],
            w.owner,
        )
        .await,
        hook(
            &pool,
            &k,
            w.project,
            "https://169.254.169.254/latest/meta-data",
            &["issues_events"],
            w.owner,
        )
        .await,
        hook(
            &pool,
            &k,
            w.project,
            &format!("http://localhost:{}/x", r.addr.port()),
            &["issues_events"],
            w.owner,
        )
        .await,
        hook(
            &pool,
            &k,
            w.project,
            &format!("https://[::ffff:127.0.0.1]:{}/x", r.addr.port()),
            &["issues_events"],
            w.owner,
        )
        .await,
    ];
    let target = issue(&pool, &w, w.owner, false).await;
    emit_issue(&pool, target, w.owner).await;
    drain_hooks(&k).await;
    due(&pool).await;
    drain_hooks(&k).await;
    assert!(r.seen().is_empty());
    let rows = deliveries(&pool).await;
    assert_eq!(rows.len(), blocked.len());
    for row in &rows {
        assert_eq!(row.status, "failed");
        assert_eq!(
            row.error_class.as_deref(),
            Some("blocked"),
            "hook {}",
            row.webhook_id
        );
    }
    // An allowlisted receiver that redirects to the metadata service is stopped at the
    // redirect.
    sqlx::query!("DELETE FROM webhooks")
        .execute(&pool)
        .await
        .unwrap();
    allow(&pool, json!(["127.0.0.1"])).await;
    let redirect = receiver(302, 0, Some("http://169.254.169.254/latest/meta-data")).await;
    hook(
        &pool,
        &k,
        w.project,
        &redirect.url("/hop"),
        &["issues_events"],
        w.owner,
    )
    .await;
    emit_issue(&pool, target, w.owner).await;
    drain_hooks(&k).await;
    assert_eq!(redirect.seen().len(), 1);
    let rows = deliveries(&pool).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].error_class.as_deref(), Some("blocked"));
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn delivery_log_is_capped_and_pruned(pool: PgPool) {
    let w = world(&pool).await;
    let k = worker(&pool);
    let r = receiver(200, 40 * 1024, None).await;
    allow(&pool, json!(["127.0.0.1"])).await;
    hook(
        &pool,
        &k,
        w.project,
        &r.url("/big"),
        &["issues_events"],
        w.owner,
    )
    .await;
    let target = issue(&pool, &w, w.owner, false).await;
    emit_issue(&pool, target, w.owner).await;
    emit_issue(&pool, target, w.owner).await;
    drain_hooks(&k).await;
    let excerpts: Vec<Option<String>> =
        sqlx::query_scalar!("SELECT response_body_excerpt FROM webhook_deliveries")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(excerpts.len(), 2);
    // An allowlisted (internal) receiver's body is never logged (WH-1); the cap itself is
    // covered by `webhooks::excerpt_is_capped`.
    assert!(excerpts.iter().all(Option::is_none));
    sqlx::query!(
        "UPDATE webhook_deliveries SET created_at=now()-interval '8 days' WHERE id=(SELECT min(id) FROM webhook_deliveries)"
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(k.prune_deliveries().await.unwrap(), 1);
    assert_eq!(deliveries(&pool).await.len(), 1);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn pipeline_and_job_status_changes_are_events(pool: PgPool) {
    let w = world(&pool).await;
    let k = worker(&pool);
    let r = receiver(200, 0, None).await;
    allow(&pool, json!(["127.0.0.1"])).await;
    hook(
        &pool,
        &k,
        w.project,
        &r.url("/ci"),
        &["pipeline_events"],
        w.owner,
    )
    .await;
    let sha = "a".repeat(40);
    let pipeline = sqlx::query_scalar!(
        r#"INSERT INTO ci_pipelines(project_id,iid,ref,sha,source,status,info,user_id)
        VALUES($1,1,'main',$2,'push','pending',
        '{"commit":{"message":"Fix the build\n\nDetails","author":"Ada <ada@example.test>","timestamp":"2026-12-14T00:00:00Z"}}',$3)
        RETURNING id"#,
        w.project,
        sha,
        w.owner
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE ci_pipelines SET status='running' WHERE id=$1",
        pipeline
    )
    .execute(&pool)
    .await
    .unwrap();
    // A write that does not change the status is not an event.
    sqlx::query!(
        "UPDATE ci_pipelines SET status='running' WHERE id=$1",
        pipeline
    )
    .execute(&pool)
    .await
    .unwrap();
    drain_hooks(&k).await;
    let seen = r.seen();
    assert_eq!(seen.len(), 2);
    let first: Value = serde_json::from_slice(&seen[0].body).unwrap();
    assert_eq!(seen[0].headers["x-bigit-event"], "Pipeline Hook");
    assert_eq!(first["object_kind"], "pipeline");
    assert_eq!(first["object_attributes"]["status"], "pending");
    assert_eq!(first["object_attributes"]["sha"], sha);
    assert_eq!(first["commit"]["title"], "Fix the build");
    assert_eq!(first["commit"]["author"]["name"], "Ada");
    assert_eq!(first["user"]["id"], w.owner);
    let second: Value = serde_json::from_slice(&seen[1].body).unwrap();
    assert_eq!(second["object_attributes"]["status"], "running");
}

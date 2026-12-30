//! SQL statement budgets for the hot read endpoints (docs/ARCHITECTURE.md §12): N+1
//! regressions fail here instead of in a load test.
//!
//! [`statements`] counts the statements a request runs through SQLx's own statement log
//! (`sqlx::query` events). One global subscriber, installed once, hands each event to the
//! collector of the thread it happens on; `statements` sets that collector only while
//! the request runs. `#[sqlx::test]` runs on a current-thread runtime, so every task of
//! the request reports to it, and tests running in parallel on other threads do not mix
//! in. (A per-thread default subscriber does not work reliably: tracing caches callsite
//! interest globally, so another test's subscriber coming and going can hide events.)
use crate::{authorization_tests::request, identity::tests::signed_in};
use axum::http::StatusCode;
use bigit_db::PgPool;
use serde_json::{Value, json};
use std::{cell::RefCell, future::Future, sync::Once};
use tracing::{
    Event, Metadata, Subscriber,
    field::{Field, Visit},
    span,
    subscriber::Interest,
};

thread_local! {
    static COLLECTED: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

struct Log;

struct Summary(String);
impl Visit for Summary {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "summary" {
            self.0 = format!("{value:?}{}", self.0);
        } else if field.name() == "elapsed" {
            self.0.push_str(&format!(" [{value:?}]"));
        }
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "summary" {
            self.0 = format!("{value}{}", self.0);
        }
    }
}

impl Subscriber for Log {
    // `sometimes` makes tracing ask `enabled` on every event, so SQLx builds its statement
    // log only on a thread that is collecting; other tests in the process pay nothing.
    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        if metadata.target() == "sqlx::query" {
            Interest::sometimes()
        } else {
            Interest::never()
        }
    }
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target() == "sqlx::query" && COLLECTED.with(|c| c.borrow().is_some())
    }
    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }
    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn event(&self, event: &Event<'_>) {
        if event.metadata().target() == "sqlx::query" {
            COLLECTED.with(|c| {
                if let Some(list) = c.borrow_mut().as_mut() {
                    let mut summary = Summary(String::new());
                    event.record(&mut summary);
                    list.push(summary.0);
                }
            });
        }
    }
    fn enter(&self, _: &span::Id) {}
    fn exit(&self, _: &span::Id) {}
}

/// Runs `work` and returns its output with the SQL statements it executed (their SQLx
/// summaries, in order).
pub(crate) async fn statements<F: Future>(work: F) -> (F::Output, Vec<String>) {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        tracing::subscriber::set_global_default(Log).expect("no other global subscriber");
    });
    COLLECTED.with(|c| *c.borrow_mut() = Some(Vec::new()));
    let output = work.await;
    let list = COLLECTED
        .with(|c| c.borrow_mut().take())
        .unwrap_or_default();
    (output, list)
}

/// The test pool for request-heavy tests. SQLx's test pools close a connection after one
/// idle second, so a test that spends time between queries (Markdown, Git) opens a new
/// connection, with its SCRAM handshake, for nearly every request, and runs on debug
/// builds for many minutes. Close it at the end of the test (`pool.close().await`):
/// SQLx drops the test database only when nothing is connected to it.
pub(crate) async fn kept_pool(
    options: sqlx::postgres::PgPoolOptions,
    connect: sqlx::postgres::PgConnectOptions,
) -> PgPool {
    options
        .idle_timeout(None)
        .connect_with(connect)
        .await
        .expect("test pool")
}

/// Requests `GET path` as `session` and checks the answer and the statement budget.
pub(crate) async fn within(
    pool: &PgPool,
    s: &crate::identity::tests::TestSession,
    path: &str,
    budget: usize,
) {
    let (response, list) = statements(request(pool, "GET", path, Some(s), None, Value::Null)).await;
    assert_eq!(response.status(), StatusCode::OK, "GET {path}");
    assert!(
        list.len() <= budget,
        "GET {path} ran {} SQL statements (budget {budget}):\n{}",
        list.len(),
        list.join("\n")
    );
    assert!(!list.is_empty(), "the statement log must see the request");
}

async fn created(
    pool: &PgPool,
    s: &crate::identity::tests::TestSession,
    path: &str,
    body: Value,
) -> Value {
    let r = request(pool, "POST", path, Some(s), None, body).await;
    assert!(r.status().is_success(), "POST {path}: {}", r.status());
    let bytes = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

/// The budgets hold however many rows a page shows: lists, details and discussions are
/// measured with several items, labels, assignees and notes each, so a query per row
/// shows up as a budget overrun.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn hot_endpoints_stay_within_statement_budgets(
    options: sqlx::postgres::PgPoolOptions,
    connect: sqlx::postgres::PgConnectOptions,
) {
    let pool = kept_pool(options, connect).await;
    let s = signed_in(&pool, false, false).await;
    let other = signed_in(&pool, false, false).await;
    let group = created(&pool, &s, "/groups", json!({"name":"Hot","path":"hot"})).await;
    let gid = group["id"].as_i64().unwrap();
    let project = created(
        &pool,
        &s,
        "/projects",
        json!({"name":"Code","path":"code","namespace_id":group["namespace_id"],"visibility":"private","initialize_with_readme":true}),
    )
    .await;
    let id = project["id"].as_i64().unwrap();
    created(
        &pool,
        &s,
        &format!("/projects/{id}/members"),
        json!({"user_id":other.user_id,"access_level":30}),
    )
    .await;
    for name in ["bug", "feature", "priority::high"] {
        created(
            &pool,
            &s,
            &format!("/groups/{gid}/labels"),
            json!({"name":name,"color":"#336699"}),
        )
        .await;
    }
    let mut last = 0;
    for i in 0..8 {
        let issue = created(
            &pool,
            &s,
            &format!("/projects/{id}/issues"),
            json!({"title":format!("Issue {i}"),"description":"See #1 and @someone","labels":["bug","priority::high"],"assignee_ids":[s.user_id, other.user_id]}),
        )
        .await;
        last = issue["iid"].as_i64().unwrap();
        for n in 0..3 {
            let who = if n % 2 == 0 { &s } else { &other };
            created(
                &pool,
                who,
                &format!("/projects/{id}/issues/{last}/discussions"),
                json!({"body":format!("Note {n}")}),
            )
            .await;
        }
    }
    let p = format!("/projects/{id}");
    // Budgets are the measured counts: authentication (1), the project or group with the
    // viewer's level (1), the rows (1), then one batch per kind of related data (assignees,
    // labels, votes, note counts, reactions, authors, and the users and issues that the
    // Markdown mentions). None of them depends on the number of rows; raise one only with a
    // reason. Merge request budgets are in `merge_requests/tests/budgets.rs`.
    within(&pool, &s, "/user", 2).await;
    // The list, every row's member avatars in one query and, for projects, every row's
    // newest pipeline in another.
    within(&pool, &s, "/projects?per_page=20", 4).await;
    within(&pool, &s, "/groups?per_page=20", 3).await;
    within(&pool, &s, &format!("/groups/{gid}/projects?per_page=20"), 5).await;
    within(&pool, &s, &p, 2).await;
    within(
        &pool,
        &s,
        &format!("{p}/issues?state=opened&per_page=20"),
        11,
    )
    .await;
    within(&pool, &s, &format!("{p}/issues/{last}"), 11).await;
    within(&pool, &s, &format!("{p}/issues/{last}/discussions"), 8).await;
    within(&pool, &s, &format!("/groups/{gid}/issues?per_page=20"), 12).await;
    within(&pool, &s, &format!("{p}/labels"), 3).await;
    // Authentication, project, and the rows: members carry name and avatar in the row
    // query itself, so showing avatars adds no statement.
    within(&pool, &s, &format!("{p}/members"), 3).await;
    pool.close().await;
}

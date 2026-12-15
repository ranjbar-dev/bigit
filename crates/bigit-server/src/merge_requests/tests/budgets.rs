//! SQL statement budgets for the merge request read endpoints (see `perf_tests`): the
//! counts must not grow with the number of merge requests, reviewers, labels or notes.
use super::*;
use crate::perf_tests::{kept_pool, within};

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn merge_request_reads_stay_within_statement_budgets(
    options: sqlx::postgres::PgPoolOptions,
    connect: sqlx::postgres::PgConnectOptions,
) {
    let pool = kept_pool(options, connect).await;
    let f = fixture(&pool, 99301).await;
    for n in 0..6 {
        let branch = format!("feature-{n}");
        f.feature(&branch);
        let mr = f
            .open(
                &pool,
                &f.developer,
                &branch,
                json!({"reviewer_ids":[f.maintainer.user_id],"assignee_ids":[f.developer.user_id]}),
            )
            .await;
        let iid = mr["iid"].as_i64().unwrap();
        let threads = format!("{}/discussions", f.mr(iid));
        for (who, body) in [
            (&f.reporter, "Looks fine, see !1"),
            (&f.maintainer, "Agreed @x"),
        ] {
            ok(&pool, "POST", &threads, who, json!({"body":body})).await;
        }
        ok(
            &pool,
            "POST",
            &threads,
            &f.reporter,
            json!({"body":"About L2","position":position(&mr, "app.txt", None, Some(2))}),
        )
        .await;
    }
    let s = &f.reporter;
    // The measured counts: authentication (1), the project with the viewer's level (1), the
    // rows (1), then one batch per kind of related row (assignees, reviewers, labels, note
    // counts, votes, resolvable threads, latest versions, reactions, authors), whatever the
    // number of merge requests, notes or reviewers.
    within(
        &pool,
        s,
        &format!("{}/merge_requests?state=opened&per_page=20", f.base),
        // Two of them read the auto-merge state and the head pipelines of the whole page.
        14,
    )
    .await;
    within(&pool, s, &f.mr(6), 14).await;
    within(&pool, s, &format!("{}/discussions", f.mr(6)), 10).await;
    within(&pool, s, &format!("{}/changes", f.mr(6)), 5).await;
    // Authentication, project, merge request, latest version, and one batch that matches
    // every commit's author and committer to accounts.
    within(&pool, s, &format!("{}/commits", f.mr(6)), 5).await;
    pool.close().await;
}

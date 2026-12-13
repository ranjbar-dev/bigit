use super::*;
use crate::{
    namespaces as ns,
    notes::{self, CrossReference},
};

async fn user(pool: &PgPool, name: &str) -> i64 {
    sqlx::query_scalar!(
        "INSERT INTO users(username,email,name,state) VALUES($1::text,$1||'@example.test',$1,'active') RETURNING id",
        name
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn make_project(pool: &PgPool, owner: i64, path: &str) -> (i64, i64) {
    let group = ns::create_group(pool, owner, None, path.into(), path)
        .await
        .unwrap();
    let project = ns::create_project(pool, owner, group, "App".into(), "app", "private".into())
        .await
        .unwrap();
    (project.id, project.namespace_id)
}

async fn issue(
    pool: &PgPool,
    project: i64,
    author: i64,
    title: &str,
    confidential: bool,
) -> (i64, i64) {
    let mut tx = pool.begin().await.unwrap();
    let ids = insert(
        &mut tx,
        &NewIssue {
            project_id: project,
            author_id: author,
            title,
            description: "",
            confidential,
            milestone_id: None,
            due_date: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    ids
}

#[sqlx::test(migrations = "./migrations")]
async fn iids_are_unique_and_gapless_under_concurrency(pool: PgPool) {
    let owner = user(&pool, "owner").await;
    let (project, _) = make_project(&pool, owner, "team").await;
    let (other, _) = make_project(&pool, owner, "other").await;
    let mut tasks = Vec::new();
    for n in 0..24 {
        let pool = pool.clone();
        let target = if n % 3 == 0 { other } else { project };
        tasks.push(tokio::spawn(async move {
            (
                target,
                issue(&pool, target, owner, "Concurrent", false).await.1,
            )
        }));
    }
    let mut mine = Vec::new();
    let mut theirs = Vec::new();
    for t in tasks {
        let (target, iid) = t.await.unwrap();
        if target == project {
            mine.push(iid)
        } else {
            theirs.push(iid)
        }
    }
    mine.sort_unstable();
    theirs.sort_unstable();
    assert_eq!(mine, (1..=16).collect::<Vec<_>>());
    assert_eq!(theirs, (1..=8).collect::<Vec<_>>());
    // A failed transaction does not burn an iid.
    let mut tx = pool.begin().await.unwrap();
    insert(
        &mut tx,
        &NewIssue {
            project_id: project,
            author_id: owner,
            title: "rolled back",
            description: "",
            confidential: false,
            milestone_id: None,
            due_date: None,
        },
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(issue(&pool, project, owner, "next", false).await.1, 17);
}

#[sqlx::test(migrations = "./migrations")]
async fn visibility_function_matches_policy(pool: PgPool) {
    let owner = user(&pool, "owner").await;
    let guest = user(&pool, "guest").await;
    let reporter = user(&pool, "reporter").await;
    let outsider = user(&pool, "outsider").await;
    let (project, _) = make_project(&pool, owner, "team").await;
    for (u, level) in [(guest, 10), (reporter, 20)] {
        ns::add_member(&pool, owner, "project", project, u, level)
            .await
            .unwrap()
            .unwrap();
    }
    let (open, _) = issue(&pool, project, owner, "Open", false).await;
    let (secret, _) = issue(&pool, project, owner, "Secret", true).await;
    let (own_secret, _) = issue(&pool, project, guest, "Mine", true).await;
    let visible = |viewer: i64, issue: i64| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar!(r#"SELECT issue_visible($1,$2) AS "v!""#, viewer, issue)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    assert!(visible(guest, open).await);
    assert!(!visible(guest, secret).await);
    assert!(visible(guest, own_secret).await);
    assert!(visible(reporter, secret).await);
    assert!(!visible(outsider, open).await);
    sqlx::query!(
        "INSERT INTO issue_assignees(issue_id,user_id) VALUES($1,$2)",
        secret,
        guest
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(visible(guest, secret).await);
    sqlx::query!(
        "UPDATE projects SET visibility='internal' WHERE id=$1",
        project
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(visible(outsider, open).await && !visible(outsider, secret).await);
    sqlx::query!(
        "UPDATE projects SET issues_enabled=false WHERE id=$1",
        project
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(!visible(reporter, open).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn cross_references_are_recorded_once(pool: PgPool) {
    let owner = user(&pool, "owner").await;
    let (project, _) = make_project(&pool, owner, "team").await;
    let (source, _) = issue(&pool, project, owner, "Source", false).await;
    let (target, _) = issue(&pool, project, owner, "Target", false).await;
    let r = CrossReference {
        source_type: "issue",
        source_id: source,
        source_project: project,
        author: owner,
        local_body: "mentioned in issue #1",
        remote_body: "mentioned in issue team/app#1",
    };
    for expected in [1, 0] {
        let mut tx = pool.begin().await.unwrap();
        assert_eq!(
            notes::cross_reference(&mut tx, &r, "issue", &[(target, project)])
                .await
                .unwrap(),
            expected
        );
        tx.commit().await.unwrap();
    }
    let rows = notes::discussions(&pool, "issue", target, owner, 0, 10)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    let note = notes::notes(&pool, &[rows[0].id]).await.unwrap();
    assert_eq!(note[0].body, "mentioned in issue #1");
    assert_eq!(note[0].system_action.as_deref(), Some("cross_reference"));
    // Readers without access to the source do not see the note.
    let outsider = user(&pool, "outsider").await;
    assert!(
        notes::discussions(&pool, "issue", target, outsider, 0, 10)
            .await
            .unwrap()
            .is_empty()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn keyset_pages_are_stable_with_equal_timestamps(pool: PgPool) {
    let owner = user(&pool, "owner").await;
    let (project, namespace) = make_project(&pool, owner, "team").await;
    for n in 0..7 {
        issue(&pool, project, owner, &format!("Issue {n}"), false).await;
    }
    // Force ties on updated_at; the id breaks them.
    sqlx::query!(
        "UPDATE issues SET updated_at='2026-01-01T00:00:00Z' WHERE project_id=$1",
        project
    )
    .execute(&pool)
    .await
    .unwrap();
    let filter = Filter {
        project_id: project,
        namespace_id: namespace,
        viewer: owner,
        see_confidential: true,
        state: None,
        confidential: None,
        author_id: None,
        assignee: Presence::Ignore,
        assignee_id: None,
        labels: &[],
        label_presence: Presence::Ignore,
        milestone: Presence::Ignore,
        milestone_title: None,
        search: None,
    };
    for desc in [true, false] {
        let mut seen = Vec::new();
        let mut after = None;
        loop {
            let order = if desc {
                Order::UpdatedDesc
            } else {
                Order::UpdatedAsc
            };
            let page = list(&pool, &filter, order, after, 3).await.unwrap();
            if page.is_empty() {
                break;
            }
            let last = page.last().unwrap();
            after = Some(After {
                key: last.updated_key,
                id: last.id,
            });
            seen.extend(page.iter().map(|i| i.id));
        }
        let mut sorted = seen.clone();
        sorted.sort_unstable();
        if desc {
            sorted.reverse();
        }
        assert_eq!(seen, sorted);
        assert_eq!(seen.len(), 7);
    }
    let stats = statistics(&pool, &filter).await.unwrap();
    assert_eq!((stats.opened, stats.closed), (7, 0));
}

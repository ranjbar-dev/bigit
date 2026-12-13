use super::*;
use crate::namespaces as ns;

async fn user(pool: &PgPool, name: &str) -> i64 {
    sqlx::query_scalar!(
        "INSERT INTO users(username,email,name,state,email_verified_at)
        VALUES($1::text,$1::text||'@example.test',$1::text,'active',now()) RETURNING id",
        name
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

struct World {
    owner: i64,
    project: i64,
    issue: i64,
}

async fn world(pool: &PgPool) -> World {
    let owner = user(pool, "owner").await;
    let group = ns::create_group(pool, owner, None, "Team".into(), "team")
        .await
        .unwrap();
    let project = ns::create_project(pool, owner, group, "App".into(), "app", "private".into())
        .await
        .unwrap()
        .id;
    let issue = sqlx::query_scalar!(
        "INSERT INTO issues(project_id,iid,title,author_id) VALUES($1,1,'Bug',$2) RETURNING id",
        project,
        owner
    )
    .fetch_one(pool)
    .await
    .unwrap();
    World {
        owner,
        project,
        issue,
    }
}

fn notice<'a>(w: &World, mentioned: &'a [String]) -> Notice<'a> {
    Notice {
        action: "new_note",
        actor: w.owner,
        project_id: w.project,
        target_type: "issue",
        target_id: w.issue,
        note_id: None,
        mentioned,
        assigned: &[],
        reviewers: &[],
        previous: &[],
    }
}

async fn jobs(pool: &PgPool, kind: &str) -> Vec<Value> {
    sqlx::query_scalar!("SELECT payload FROM jobs WHERE kind=$1 ORDER BY id", kind)
        .fetch_all(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn the_outbox_commits_with_the_change(pool: PgPool) {
    let w = world(&pool).await;
    let alice = user(&pool, "alice").await;
    let names = vec!["Alice".to_owned(), "nobody".to_owned()];
    // Rolled back: nothing queued.
    let mut tx = pool.begin().await.unwrap();
    enqueue(&mut tx, &notice(&w, &names)).await.unwrap();
    tx.rollback().await.unwrap();
    assert!(jobs(&pool, "notify").await.is_empty());
    // Committed: one fan-out job with ids only.
    let mut tx = pool.begin().await.unwrap();
    enqueue(&mut tx, &notice(&w, &names)).await.unwrap();
    tx.commit().await.unwrap();
    let queued = jobs(&pool, "notify").await;
    assert_eq!(queued.len(), 1);
    let f = Fanout::from_payload(&queued[0]).unwrap();
    assert_eq!(f.mentioned, vec![alice]);
    assert_eq!((f.target_type.as_str(), f.target_id), ("issue", w.issue));
    assert!(Fanout::from_payload(&json!({"target_type":"project"})).is_none());
}

#[sqlx::test(migrations = "./migrations")]
async fn fan_out_is_idempotent_and_checks_access(pool: PgPool) {
    let w = world(&pool).await;
    let member = user(&pool, "member").await;
    let outsider = user(&pool, "outsider").await;
    sqlx::query!(
        "INSERT INTO members(user_id,source_type,source_id,access_level) VALUES($1,'project',$2,20)",
        member,
        w.project
    )
    .execute(&pool)
    .await
    .unwrap();
    let f = Fanout::from_payload(&json!({
        "action":"new_note","actor_id":w.owner,"project_id":w.project,
        "target_type":"issue","target_id":w.issue,"mentioned":[member,outsider]
    }))
    .unwrap();
    let chosen = [(member, "mentioned"), (outsider, "mentioned")];
    // The outsider cannot read the private project: never queued.
    assert_eq!(fan_out(&pool, 99, &f, &chosen).await.unwrap(), 1);
    assert_eq!(fan_out(&pool, 99, &f, &chosen).await.unwrap(), 0);
    let sent = jobs(&pool, "send_email").await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["user_id"], member);
    assert_eq!(sent[0]["reason"], "mentioned");
    // Candidates: the member watches nothing, but is named by the event; the actor never.
    let list = candidates(&pool, &f, true, true).await.unwrap();
    assert!(list.iter().all(|c| c.user_id != w.owner));
    let m = list.iter().find(|c| c.user_id == member).unwrap();
    assert!(m.watcher && !m.participant && m.level == "participating");
}

#[sqlx::test(migrations = "./migrations")]
async fn subscriptions_default_to_participation(pool: PgPool) {
    let w = world(&pool).await;
    let other = user(&pool, "other").await;
    assert!(subscribed(&pool, w.owner, "issue", w.issue).await.unwrap());
    assert!(!subscribed(&pool, other, "issue", w.issue).await.unwrap());
    set_subscription(&pool, other, w.project, "issue", w.issue, true)
        .await
        .unwrap();
    assert!(subscribed(&pool, other, "issue", w.issue).await.unwrap());
    unsubscribe(&pool, w.owner, "issue", w.issue).await.unwrap();
    assert!(!subscribed(&pool, w.owner, "issue", w.issue).await.unwrap());
    // A token for a target that does not exist changes nothing.
    unsubscribe(&pool, w.owner, "mr", 12345).await.unwrap();
    let rows = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM subscriptions"#)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn overrides_list_only_readable_sources(pool: PgPool) {
    let w = world(&pool).await;
    let other = user(&pool, "other").await;
    for (who, kind, id, level) in [
        (w.owner, "project", w.project, "watch"),
        (other, "project", w.project, "watch"),
        (w.owner, "group", 1, "global"),
    ] {
        sqlx::query!(
            "INSERT INTO notification_settings(user_id,source_type,source_id,level) VALUES($1,$2,$3,$4)",
            who,
            kind,
            id,
            level
        )
        .execute(&pool)
        .await
        .unwrap();
    }
    let mine = overrides(&pool, w.owner, None, 10).await.unwrap();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].full_path, "team/app");
    assert!(
        overrides(&pool, w.owner, Some(("project", w.project)), 10)
            .await
            .unwrap()
            .is_empty()
    );
    // Lost access hides the override.
    assert!(overrides(&pool, other, None, 10).await.unwrap().is_empty());
}

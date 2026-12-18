//! Notification delivery against a real database and an in-memory mail transport.
use super::*;
use bigit_db::{
    PgPool, namespaces as ns,
    notifications::{self as store, Notice},
};
use std::collections::BTreeSet;

mod telegram;
mod webhooks;

fn worker(pool: &PgPool) -> Worker {
    Worker {
        pool: pool.clone(),
        mailer: Mailer::capture(),
        key: MasterKey::generate().unwrap(),
        http: crate::webhooks::client().unwrap(),
        telegram: bigit_core::telegram::Bot::new().unwrap(),
    }
}

async fn drain(w: &Worker) {
    for _ in 0..200 {
        if !w.step("test", &KINDS.map(str::to_owned)).await.unwrap() {
            return;
        }
    }
    panic!("queue did not drain");
}

/// Usernames of everyone who got an email, and the raw messages.
async fn inbox(w: &Worker) -> (BTreeSet<String>, Vec<String>) {
    let mut names = BTreeSet::new();
    let mut raw = Vec::new();
    for (to, message) in w.mailer.captured().await {
        for address in to {
            names.insert(address.split('@').next().unwrap().to_owned());
        }
        raw.push(message);
    }
    (names, raw)
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

async fn user(pool: &PgPool, name: &str) -> i64 {
    sqlx::query_scalar!(
        "INSERT INTO users(username,email,name,state,email_verified_at)
        VALUES($1::text,$1::text||'@example.test',initcap($1::text),'active',now()) RETURNING id",
        name
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn level(pool: &PgPool, user: i64, source: Option<(&str, i64)>, level: &str) {
    let (kind, id) = source.unzip();
    sqlx::query!(
        "INSERT INTO notification_settings(user_id,source_type,source_id,level) VALUES($1,$2,$3,$4)",
        user,
        kind,
        id,
        level
    )
    .execute(pool)
    .await
    .unwrap();
}

async fn comment(pool: &PgPool, project: i64, issue: i64, author: i64) -> i64 {
    let discussion = sqlx::query_scalar!(
        "INSERT INTO discussions(project_id,noteable_type,noteable_id,individual_note)
        VALUES($1,'issue',$2,true) RETURNING id",
        project,
        issue
    )
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query_scalar!(
        "INSERT INTO notes(discussion_id,author_id,body_md) VALUES($1,$2,'A comment') RETURNING id",
        discussion,
        author
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

struct World {
    owner: i64,
    group: i64,
    subgroup: i64,
    project: i64,
}

/// `top/sub/app`, private, owned by `owner`.
async fn world(pool: &PgPool) -> World {
    let owner = user(pool, "owner").await;
    let top = ns::create_group(pool, owner, None, "Top".into(), "top")
        .await
        .unwrap();
    let group = top.id;
    let sub = ns::create_group(pool, owner, Some(top), "Sub".into(), "sub")
        .await
        .unwrap();
    let subgroup = sub.id;
    let project = ns::create_project(pool, owner, sub, "App".into(), "app", "private".into())
        .await
        .unwrap()
        .id;
    World {
        owner,
        group,
        subgroup,
        project,
    }
}

async fn member(pool: &PgPool, w: &World, name: &str, access: i16) -> i64 {
    let id = user(pool, name).await;
    ns::add_member(pool, w.owner, "group", w.group, id, access)
        .await
        .unwrap()
        .unwrap();
    id
}

async fn issue(pool: &PgPool, w: &World, author: i64, confidential: bool) -> i64 {
    sqlx::query_scalar!(
        "INSERT INTO issues(project_id,iid,title,author_id,confidential,description_md)
        VALUES($1,(SELECT coalesce(max(iid),0)+1 FROM issues WHERE project_id=$1),'Crash on start',$2,$3,'Steps')
        RETURNING id",
        w.project,
        author,
        confidential
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn notify(pool: &PgPool, n: &Notice<'_>) {
    let mut tx = pool.begin().await.unwrap();
    store::enqueue(&mut tx, n).await.unwrap();
    tx.commit().await.unwrap();
}

fn notice<'a>(
    action: &'a str,
    w: &World,
    actor: i64,
    target: i64,
    note: Option<i64>,
    mentioned: &'a [String],
) -> Notice<'a> {
    Notice {
        action,
        actor,
        project_id: w.project,
        target_type: "issue",
        target_id: target,
        note_id: note,
        mentioned,
        assigned: &[],
        reviewers: &[],
        previous: &[],
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn recipients_follow_levels_subscriptions_and_access(pool: PgPool) {
    let w = world(&pool).await;
    let author = member(&pool, &w, "author", 10).await;
    let actor = member(&pool, &w, "actor", 30).await;
    let global_watch = member(&pool, &w, "globalwatch", 20).await;
    level(&pool, global_watch, None, "watch").await;
    let group_watch = member(&pool, &w, "groupwatch", 20).await;
    level(&pool, group_watch, Some(("group", w.group)), "watch").await;
    // The nearest group wins: watch on the top group, mention on the subgroup.
    let sub_override = member(&pool, &w, "suboverride", 20).await;
    level(&pool, sub_override, Some(("group", w.group)), "watch").await;
    level(&pool, sub_override, Some(("group", w.subgroup)), "mention").await;
    // The project setting wins over the account default.
    let project_override = member(&pool, &w, "projectoverride", 20).await;
    level(&pool, project_override, None, "watch").await;
    level(
        &pool,
        project_override,
        Some(("project", w.project)),
        "participating",
    )
    .await;
    // `global` on the project inherits the group's watch.
    let inherits = member(&pool, &w, "inherits", 20).await;
    level(&pool, inherits, Some(("group", w.subgroup)), "watch").await;
    level(&pool, inherits, Some(("project", w.project)), "global").await;
    member(&pool, &w, "plain", 20).await;
    let subscriber = member(&pool, &w, "subscriber", 20).await;
    let unsubscribed = member(&pool, &w, "unsubscribed", 20).await;
    let mentioned = member(&pool, &w, "mentioned", 10).await;
    level(&pool, mentioned, None, "mention").await;
    let disabled = member(&pool, &w, "disabled", 20).await;
    level(&pool, disabled, None, "disabled").await;
    let blocked = member(&pool, &w, "blocked", 20).await;
    let outsider = user(&pool, "outsider").await;
    level(&pool, outsider, Some(("project", w.project)), "watch").await;
    let bot = member(&pool, &w, "bot", 20).await;
    level(&pool, bot, None, "watch").await;
    let unverified = member(&pool, &w, "unverified", 20).await;
    level(&pool, unverified, None, "watch").await;
    sqlx::query!(
        "UPDATE users SET is_bot=(id=$1),state=CASE WHEN id=$2 THEN 'blocked' ELSE state END,
        email_verified_at=CASE WHEN id=$3 THEN NULL ELSE email_verified_at END WHERE id=ANY($4)",
        bot,
        blocked,
        unverified,
        &[bot, blocked, unverified][..]
    )
    .execute(&pool)
    .await
    .unwrap();

    let target = issue(&pool, &w, author, false).await;
    sqlx::query!(
        "INSERT INTO issue_assignees(issue_id,user_id) VALUES($1,$2)",
        target,
        disabled
    )
    .execute(&pool)
    .await
    .unwrap();
    for earlier in [unsubscribed, blocked] {
        comment(&pool, w.project, target, earlier).await;
    }
    store::set_subscription(&pool, subscriber, w.project, "issue", target, true)
        .await
        .unwrap();
    store::set_subscription(&pool, unsubscribed, w.project, "issue", target, false)
        .await
        .unwrap();

    let note = comment(&pool, w.project, target, actor).await;
    let names = vec!["mentioned".to_owned(), "outsider".to_owned()];
    notify(
        &pool,
        &notice("new_note", &w, actor, target, Some(note), &names),
    )
    .await;
    let k = worker(&pool);
    drain(&k).await;
    let (got, raw) = inbox(&k).await;
    assert_eq!(
        got,
        set(&[
            "author",
            "globalwatch",
            "groupwatch",
            "inherits",
            "subscriber",
            "mentioned"
        ])
    );
    let to = |name: &str| {
        raw.iter()
            .find(|m| m.contains(&format!("To: {name}@")))
            .unwrap()
            .clone()
    };
    assert!(to("subscriber").contains("X-BiGit-NotificationReason: subscribed"));
    assert!(to("mentioned").contains("X-BiGit-NotificationReason: mentioned"));
    assert!(!to("author").contains("X-BiGit-NotificationReason"));
    assert!(to("author").contains("Subject: Re: App | Crash on start (#1)"));
    assert!(to("author").contains("A comment"));
    assert!(to("author").contains(&format!("#note_{note}")));

    // The unsubscribe link opens to exactly this user and issue.
    let header = to("subscriber");
    let token = header
        .split("/api/v1/notifications/unsubscribe/")
        .nth(1)
        .unwrap()
        .split('>')
        .next()
        .unwrap();
    let opened = k.key.open_unsubscribe(token, 0).unwrap();
    assert_eq!(
        (opened.user_id, opened.target_type, opened.target_id),
        (subscriber, "issue", target)
    );
    assert!(worker(&pool).key.open_unsubscribe(token, 0).is_none());
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn confidential_issues_reach_only_readers(pool: PgPool) {
    let w = world(&pool).await;
    let author = member(&pool, &w, "author", 10).await;
    let guest = member(&pool, &w, "guest", 10).await;
    let reporter = member(&pool, &w, "reporter", 20).await;
    for u in [guest, reporter] {
        level(&pool, u, None, "watch").await;
    }
    let target = issue(&pool, &w, author, true).await;
    notify(&pool, &notice("close", &w, w.owner, target, None, &[])).await;
    let k = worker(&pool);
    drain(&k).await;
    assert_eq!(inbox(&k).await.0, set(&["author", "reporter"]));
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn access_is_checked_again_when_sending(pool: PgPool) {
    let w = world(&pool).await;
    let author = member(&pool, &w, "author", 20).await;
    let leaver = member(&pool, &w, "leaver", 20).await;
    let quitter = member(&pool, &w, "quitter", 20).await;
    for u in [leaver, quitter] {
        level(&pool, u, None, "watch").await;
    }
    let target = issue(&pool, &w, author, false).await;
    notify(&pool, &notice("reopen", &w, w.owner, target, None, &[])).await;
    let k = worker(&pool);
    // Fan out only: the notify job is the only one due.
    assert!(k.step("test", &KINDS.map(str::to_owned)).await.unwrap());
    let queued = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM jobs WHERE kind='send_email' AND state='queued'"#
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(queued, 3);
    // Between fan-out and sending: one loses access, one disables notifications.
    sqlx::query!(
        "DELETE FROM members WHERE user_id=$1 AND source_type='group' AND source_id=$2",
        leaver,
        w.group
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE notification_settings SET level='disabled' WHERE user_id=$1",
        quitter
    )
    .execute(&pool)
    .await
    .unwrap();
    drain(&k).await;
    assert_eq!(inbox(&k).await.0, set(&["author"]));
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn retried_fan_out_never_sends_twice(pool: PgPool) {
    let w = world(&pool).await;
    let author = member(&pool, &w, "author", 20).await;
    let assignee = member(&pool, &w, "assignee", 20).await;
    let target = issue(&pool, &w, author, false).await;
    let assigned = [assignee];
    notify(
        &pool,
        &Notice {
            assigned: &assigned,
            ..notice("reassign", &w, w.owner, target, None, &[])
        },
    )
    .await;
    let k = worker(&pool);
    drain(&k).await;
    // Run the same fan-out again, as a retry after a lost lease would.
    sqlx::query!("UPDATE jobs SET state='queued',attempts=0,run_at=now() WHERE kind='notify'")
        .execute(&pool)
        .await
        .unwrap();
    drain(&k).await;
    let (got, raw) = inbox(&k).await;
    assert_eq!(got, set(&["author", "assignee"]));
    assert_eq!(raw.len(), 2);
    let mail = raw.iter().find(|m| m.contains("To: assignee@")).unwrap();
    assert!(mail.contains("X-BiGit-NotificationReason: assigned"));
    assert!(mail.contains("changed the assignees of issue #1"));
    let jobs = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM jobs WHERE kind='send_email' AND state='completed'"#
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(jobs, 2);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn deleted_notes_and_new_mentions(pool: PgPool) {
    let w = world(&pool).await;
    let author = member(&pool, &w, "author", 20).await;
    let watcher = member(&pool, &w, "watcher", 20).await;
    level(&pool, watcher, None, "watch").await;
    member(&pool, &w, "named", 20).await;
    let target = issue(&pool, &w, author, false).await;
    let note = comment(&pool, w.project, target, w.owner).await;
    notify(
        &pool,
        &notice("new_note", &w, w.owner, target, Some(note), &[]),
    )
    .await;
    sqlx::query!("DELETE FROM notes WHERE id=$1", note)
        .execute(&pool)
        .await
        .unwrap();
    let names = vec!["named".to_owned()];
    notify(
        &pool,
        &notice("new_mentions", &w, w.owner, target, None, &names),
    )
    .await;
    let k = worker(&pool);
    drain(&k).await;
    // The deleted note is never sent; a new mention reaches only the named user.
    let (got, raw) = inbox(&k).await;
    assert_eq!(got, set(&["named"]));
    assert!(raw[0].contains("mentioned you in issue #1"));
    assert!(raw[0].contains("Steps"));
}

/// A finished pipeline of `w.project` started by `user`, with one failed job.
async fn pipeline(pool: &PgPool, w: &World, user: i64, status: &str) -> i64 {
    let id = sqlx::query_scalar!(
        r#"INSERT INTO ci_pipelines(project_id,iid,ref,sha,source,status,info,user_id)
        VALUES($1,(SELECT coalesce(max(iid),0)+1 FROM ci_pipelines WHERE project_id=$1),'main',
        '0123456789abcdef0123456789abcdef01234567','push',$3,
        '{"commit":{"message":"Fix the build\nDetails AWS_SECRET=x"}}',$2) RETURNING id"#,
        w.project,
        user,
        status
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let stage = sqlx::query_scalar!(
        "INSERT INTO ci_stages(pipeline_id,name,position,status) VALUES($1,'test',0,$2) RETURNING id",
        id,
        status
    )
    .fetch_one(pool)
    .await
    .unwrap();
    for (name, allow) in [("rspec", false), ("flaky", true)] {
        sqlx::query!(
            "INSERT INTO ci_jobs(pipeline_id,project_id,stage_id,stage_position,name,status,when_,spec,allow_failure)
            VALUES($1,$2,$3,0,$4,'failed','on_success','{}',$5)",
            id,
            w.project,
            stage,
            name,
            allow
        )
        .execute(pool)
        .await
        .unwrap();
    }
    id
}

async fn pipeline_email(pool: &PgPool, pipeline: i64, user: i64, status: &str) {
    bigit_db::enqueue(
        pool,
        "send_email",
        serde_json::json!({"event":"pipeline","status":status,"pipeline_id":pipeline,"user_id":user}),
    )
    .await
    .unwrap();
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn pipeline_emails_reach_the_author_when_allowed(pool: PgPool) {
    let w = world(&pool).await;
    let w_ = worker(&pool);
    let dev = member(&pool, &w, "dev", 30).await;
    let failed = pipeline(&pool, &w, dev, "failed").await;
    pipeline_email(&pool, failed, dev, "failed").await;
    drain(&w_).await;
    let (names, raw) = inbox(&w_).await;
    assert_eq!(names, set(&["dev"]));
    let mail = raw[0].replace("=\r\n", "");
    assert!(mail.contains("Failed pipeline for main | 01234567"));
    assert!(mail.contains("Commit title: Fix the build"));
    assert!(!mail.contains("AWS_SECRET"));
    assert!(mail.contains("test / rspec ("));
    assert!(!mail.contains("flaky"));
    assert!(mail.contains(&format!("/top/sub/app/-/pipelines/{failed}")));
    assert!(mail.contains("Triggered by: Dev (@dev)"));

    // A fixed email for a pipeline that is no longer successful is dropped.
    pipeline_email(&pool, failed, dev, "fixed").await;
    // `mention` and `disabled` levels get no pipeline email.
    level(&pool, dev, Some(("project", w.project)), "mention").await;
    pipeline_email(&pool, failed, dev, "failed").await;
    drain(&w_).await;
    assert_eq!(inbox(&w_).await.1.len(), 1);

    // Access is checked when sending: a removed member gets nothing.
    sqlx::query!(
        "UPDATE notification_settings SET level='watch' WHERE user_id=$1",
        dev
    )
    .execute(&pool)
    .await
    .unwrap();
    let fixed = pipeline(&pool, &w, dev, "success").await;
    pipeline_email(&pool, fixed, dev, "fixed").await;
    drain(&w_).await;
    let (_, raw) = inbox(&w_).await;
    assert_eq!(raw.len(), 2);
    assert!(raw[1].contains("Fixed pipeline for main"));
    sqlx::query!("DELETE FROM members WHERE user_id=$1", dev)
        .execute(&pool)
        .await
        .unwrap();
    pipeline_email(&pool, failed, dev, "failed").await;
    drain(&w_).await;
    assert_eq!(inbox(&w_).await.1.len(), 2);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn audit_chain_is_verified_once_per_interval(pool: PgPool) {
    let w = worker(&pool);
    user(&pool, "chain").await;
    let first = w
        .verify_audit_chain()
        .await
        .unwrap()
        .expect("due on first run");
    assert!(first.intact(), "{first:?}");
    let status = bigit_db::audit_chain::status(&pool).await.unwrap().unwrap();
    assert_eq!(status.result, first);
    // Not due again within the interval.
    assert!(w.verify_audit_chain().await.unwrap().is_none());
}

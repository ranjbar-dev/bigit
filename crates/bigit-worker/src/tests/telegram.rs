//! Telegram notifications end to end: a real Postgres with its triggers, the real client,
//! and a local HTTP server in place of the Bot API.
use super::*;
use bigit_core::net::Allowlist;
use bigit_core::telegram::Bot;
use bigit_db::telegram as db;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const TOKEN: &str = "123456789:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const BOT: i64 = 123_456_789;

/// What the fake Bot API saw, and the updates it will hand out.
#[derive(Clone, Default)]
struct Api {
    sent: Arc<Mutex<Vec<(i64, String)>>>,
    updates: Arc<Mutex<Vec<Value>>>,
    /// Chats that blocked the bot.
    blocked: Arc<Mutex<Vec<i64>>>,
}

impl Api {
    fn answer(&self, path: &str, body: &Value) -> (u16, Value) {
        let Some(method) = path.strip_prefix(&format!("/bot{TOKEN}/")) else {
            return (401, json!({"ok":false}));
        };
        match method {
            "getUpdates" => {
                let offset = body["offset"].as_i64().unwrap();
                let updates = self.updates.lock().unwrap();
                let new: Vec<&Value> = updates
                    .iter()
                    .filter(|u| u["update_id"].as_i64().unwrap() >= offset)
                    .collect();
                (200, json!({"ok":true,"result":new}))
            }
            "sendMessage" => {
                let chat = body["chat_id"].as_i64().unwrap();
                if self.blocked.lock().unwrap().contains(&chat) {
                    return (403, json!({"ok":false}));
                }
                assert_eq!(body["parse_mode"], "HTML");
                let text = body["text"].as_str().unwrap().to_owned();
                self.sent.lock().unwrap().push((chat, text));
                (200, json!({"ok":true,"result":{}}))
            }
            "getMe" => (
                200,
                json!({"ok":true,"result":{"id":BOT,"username":"bigit_bot"}}),
            ),
            _ => (200, json!({"ok":true,"result":true})),
        }
    }

    fn say(&self, id: i64, chat: i64, kind: &str, text: &str) {
        self.updates
            .lock()
            .unwrap()
            .push(json!({"update_id":id,"message":{
            "chat":{"id":chat,"type":kind},"text":text,
            "from":{"is_bot":false,"first_name":"Ann","username":"ann"}}}));
    }

    /// Messages since the last call.
    fn take(&self) -> Vec<(i64, String)> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }
}

async fn start(pool: &PgPool) -> (Worker, Api) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let api = Api::default();
    let me = api.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let me = me.clone();
            tokio::spawn(async move {
                let (mut buf, mut chunk) = (Vec::new(), [0u8; 4096]);
                let (head, length) = loop {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let text = String::from_utf8_lossy(&buf[..i]).to_ascii_lowercase();
                        let length: usize = text
                            .split("\r\n")
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .map_or(0, |v| v.trim().parse().unwrap());
                        break (i + 4, length);
                    }
                };
                while buf.len() < head + length {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let line = String::from_utf8_lossy(&buf[..head]).into_owned();
                let path = line.split(' ').nth(1).unwrap_or_default();
                let body = serde_json::from_slice(&buf[head..]).unwrap_or(Value::Null);
                let (status, reply) = me.answer(path, &body);
                let reply = reply.to_string();
                let _ = socket
                    .write_all(
                        format!(
                            "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                            reply.len()
                        )
                        .as_bytes(),
                    )
                    .await;
            });
        }
    });
    let mut w = worker(pool);
    let allow = Allowlist::parse(["127.0.0.1"]).unwrap();
    w.telegram = Bot::at(&format!("http://{addr}"), allow).unwrap();
    let sealed = w
        .key
        .seal_column("telegram_bot", "token_enc", 1, TOKEN.as_bytes())
        .unwrap();
    let admin = user(pool, "telegramadmin").await;
    db::set_bot(pool, Some(admin), &sealed, BOT, "bigit_bot")
        .await
        .unwrap();
    (w, api)
}

/// Connect `user` to `chat` with these choices.
async fn connected(pool: &PgPool, user: i64, chat: i64, scope: &str, events: &[&str]) {
    let events: Vec<String> = events.iter().map(|e| (*e).to_owned()).collect();
    sqlx::query!(
        "INSERT INTO telegram_accounts(user_id,bot_id,chat_id,events,scope) VALUES($1,$2,$3,$4,$5)",
        user,
        BOT,
        chat,
        &events,
        scope
    )
    .execute(pool)
    .await
    .unwrap();
}

async fn run(w: &Worker) {
    let kinds: Vec<String> = ["send_email", "notify", "telegram_event", "telegram_send"]
        .map(str::to_owned)
        .into();
    for _ in 0..200 {
        if !w.step("test", &kinds).await.unwrap() {
            return;
        }
    }
    panic!("queue did not drain");
}

fn chats(sent: &[(i64, String)]) -> BTreeSet<i64> {
    sent.iter().map(|(chat, _)| *chat).collect()
}

#[tokio::test]
async fn the_client_identifies_the_bot_and_refuses_bad_tokens() {
    // Covered without a database: the shape check happens before any request.
    let bot = Bot::at("http://127.0.0.1:9", Allowlist::default()).unwrap();
    assert_eq!(
        bot.identify(&"nope".to_owned().into()).await,
        Err(bigit_core::telegram::Error::Token)
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn chats_connect_with_a_link_and_disconnect(pool: PgPool) {
    let (w, api) = start(&pool).await;
    let identity = w.telegram.identify(&TOKEN.to_owned().into()).await.unwrap();
    assert_eq!(
        (identity.id, identity.username.as_str()),
        (BOT, "bigit_bot")
    );
    let ann = user(&pool, "ann").await;
    let code = "k".repeat(43);
    db::create_link(&pool, ann, &digest(&code), 10)
        .await
        .unwrap();
    api.say(10, -5, "group", &format!("/start {code}"));
    api.say(11, 5, "private", &format!("/start {code}"));
    api.say(12, 6, "private", &format!("/start {code}"));
    api.say(13, 6, "private", "hello");
    assert!(w.telegram_poll().await.unwrap());
    let sent = api.take();
    assert_eq!(sent.len(), 3, "groups are ignored: {sent:?}");
    assert!(sent[0].0 == 5 && sent[0].1.contains("<b>@ann</b>"));
    assert!(sent[1].1.contains("expired") && sent[2].1.contains("To connect"));
    let account = db::account(&pool, ann).await.unwrap().unwrap();
    assert_eq!(account.telegram_username.as_deref(), Some("ann"));
    assert_eq!(account.events, bigit_core::telegram::defaults());
    // Processed updates are not handled again.
    assert!(w.telegram_poll().await.unwrap());
    assert!(api.take().is_empty());
    // The owner hears about the new connection by email only.
    run(&w).await;
    let (names, raw) = inbox(&w).await;
    assert_eq!(names, set(&["ann"]));
    assert!(raw[0].contains("Telegram connected"));
    assert!(api.take().is_empty());

    api.say(14, 5, "private", "/stop");
    w.telegram_poll().await.unwrap();
    assert!(api.take()[0].1.contains("Disconnected"));
    assert!(db::account(&pool, ann).await.unwrap().is_none());
    db::remove_bot(&pool, ann).await.unwrap();
    assert!(!w.telegram_poll().await.unwrap());
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn pushes_pipelines_and_jobs_reach_who_chose_them(pool: PgPool) {
    let (w, api) = start(&pool).await;
    let world = world(&pool).await;
    let all = [
        "push",
        "tag_push",
        "pipeline_started",
        "pipeline_succeeded",
        "pipeline_failed",
        "job_started",
        "job_succeeded",
        "job_failed",
    ];
    let actor = member(&pool, &world, "actor", 30).await;
    connected(&pool, actor, 1, "own", &all).await;
    let team = member(&pool, &world, "team", 20).await;
    connected(&pool, team, 2, "projects", &all).await;
    let own_only = member(&pool, &world, "ownonly", 30).await;
    connected(&pool, own_only, 3, "own", &all).await;
    let muted = member(&pool, &world, "muted", 30).await;
    level(&pool, muted, Some(("project", world.project)), "disabled").await;
    connected(&pool, muted, 4, "projects", &all).await;
    let guest = member(&pool, &world, "guest", 10).await;
    connected(&pool, guest, 5, "projects", &all).await;
    let outsider = user(&pool, "outsider").await;
    connected(&pool, outsider, 6, "projects", &all).await;
    let picky = member(&pool, &world, "picky", 30).await;
    connected(&pool, picky, 7, "projects", &["job_failed"]).await;

    let sha = "a".repeat(40);
    bigit_db::git::pushed(
        &pool,
        world.project,
        actor,
        json!([{"ref_name":"refs/heads/main","old_sha":"0".repeat(40),"new_sha":sha}]),
    )
    .await
    .unwrap();
    run(&w).await;
    let sent = api.take();
    assert_eq!(chats(&sent), BTreeSet::from([1, 2]));
    assert_eq!(sent.len(), 2);
    assert!(sent[0].1.contains("pushed to") && sent[0].1.contains("<b>main</b> created"));

    let pipeline = sqlx::query_scalar!(
        "INSERT INTO ci_pipelines(project_id,iid,ref,sha,source,status,info,user_id)
        VALUES($1,1,'main',$2,'push','created','{\"commit\":{\"message\":\"Fix <it>\\nbody\"}}',$3) RETURNING id",
        world.project,
        sha,
        actor
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let stage = sqlx::query_scalar!(
        "INSERT INTO ci_stages(pipeline_id,name,position,status) VALUES($1,'test',0,'pending') RETURNING id",
        pipeline
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let job = sqlx::query_scalar!(
        "INSERT INTO ci_jobs(pipeline_id,project_id,stage_id,stage_position,name,status,when_,spec,user_id)
        VALUES($1,$2,$3,0,'unit','pending','on_success','{}',$4) RETURNING id",
        pipeline,
        world.project,
        stage,
        actor
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    run(&w).await;
    assert!(api.take().is_empty(), "nothing started yet");

    let status = |status: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query!(
                "UPDATE ci_jobs SET status=$2,started_at=coalesce(started_at,now()) WHERE id=$1",
                job,
                status
            )
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query!(
                "UPDATE ci_pipelines SET status=$2,started_at=coalesce(started_at,now()) WHERE id=$1",
                pipeline,
                status
            )
            .execute(&pool)
            .await
            .unwrap();
        }
    };
    status("running").await;
    run(&w).await;
    let sent = api.take();
    assert_eq!(chats(&sent), BTreeSet::from([1, 2]));
    assert_eq!(sent.len(), 4, "job and pipeline, two people: {sent:?}");
    assert!(sent.iter().all(|(_, t)| t.contains("started")));
    assert!(sent.iter().any(|(_, t)| t.contains("Fix &lt;it&gt;")));

    // The same status again is not news; failing is.
    status("running").await;
    status("failed").await;
    run(&w).await;
    let sent = api.take();
    assert_eq!(chats(&sent), BTreeSet::from([1, 2, 7]));
    assert_eq!(sent.len(), 5);
    assert!(sent.iter().all(|(_, t)| t.contains("failed")));

    // Retried: no second "pipeline started", but the job starts and succeeds.
    status("running").await;
    status("success").await;
    run(&w).await;
    let sent = api.take();
    assert!(
        !sent
            .iter()
            .any(|(_, t)| t.contains("Pipeline") && t.contains("started"))
    );
    assert_eq!(sent.len(), 6);

    // Access is checked again when a message is sent.
    status("failed").await;
    let events = ["telegram_event".to_owned()];
    while w.step("test", &events).await.unwrap() {}
    sqlx::query!("DELETE FROM members WHERE user_id=$1", team)
        .execute(&pool)
        .await
        .unwrap();
    run(&w).await;
    assert!(!chats(&api.take()).contains(&2));

    // A chat that blocked the bot gets nothing more.
    api.blocked.lock().unwrap().push(1);
    status("success").await;
    run(&w).await;
    assert!(!db::account(&pool, actor).await.unwrap().unwrap().reachable);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn issue_notifications_and_security_alerts(pool: PgPool) {
    let (w, api) = start(&pool).await;
    let world = world(&pool).await;
    let author = member(&pool, &world, "author", 30).await;
    let actor = member(&pool, &world, "actor", 30).await;
    let quiet = member(&pool, &world, "quiet", 30).await;
    let named = member(&pool, &world, "named", 30).await;
    connected(&pool, author, 1, "own", &["issue_comment", "security"]).await;
    connected(&pool, actor, 2, "own", &["issue_comment"]).await;
    connected(&pool, quiet, 3, "own", &["push"]).await;
    connected(&pool, named, 4, "own", &["mentioned"]).await;
    let target = issue(&pool, &world, author, false).await;
    let note = comment(&pool, world.project, target, actor).await;
    let mentioned = ["named".to_owned(), "quiet".to_owned()];
    notify(
        &pool,
        &notice("new_note", &world, actor, target, Some(note), &mentioned),
    )
    .await;
    run(&w).await;
    let sent = api.take();
    assert_eq!(chats(&sent), BTreeSet::from([1, 4]), "{sent:?}");
    assert!(sent.iter().all(|(_, t)| t.contains("Crash on start")));
    assert!(
        sent.iter().all(|(_, t)| !t.contains("A comment")),
        "comment text stays in BiGit"
    );

    let secret = issue(&pool, &world, author, true).await;
    let note = comment(&pool, world.project, secret, actor).await;
    notify(
        &pool,
        &notice("new_note", &world, actor, secret, Some(note), &[]),
    )
    .await;
    run(&w).await;
    let sent = api.take();
    assert_eq!(chats(&sent), BTreeSet::from([1]));
    assert!(!sent[0].1.contains("Crash") && sent[0].1.contains("(confidential)"));

    for user in [author, actor] {
        bigit_db::enqueue(&pool, "send_email", json!({"event":"login","user_id":user}))
            .await
            .unwrap();
    }
    run(&w).await;
    let sent = api.take();
    assert_eq!(chats(&sent), BTreeSet::from([1]));
    assert!(sent[0].1.contains("New sign-in"));

    sqlx::query!("UPDATE jobs SET updated_at=now()-interval '8 days'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(db::prune(&pool, 7).await.unwrap() >= 4);
    let left = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM jobs WHERE kind='send_email'"#)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(left > 0, "other jobs are kept");
}

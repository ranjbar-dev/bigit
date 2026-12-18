//! Telegram notifications (NOT-3): the signed-in user's connection and choices, and the
//! administrator's bot. The worker receives the bot's messages (which redeem the one-time
//! links created here) and sends the notifications.
use crate::identity::{AdminSudo, Authorized, Session, master};
use axum::{Json, Router, http::StatusCode as Status};
use bigit_core::telegram as rules;
use bigit_db::{PgPool, telegram as db};
use bigit_server::telegram_api as api;
use secrecy::{ExposeSecret, SecretString};

type Result<T> = std::result::Result<T, Status>;

const BAD: Status = Status::BAD_REQUEST;
const MISSING: Status = Status::NOT_FOUND;
/// How long a connection link works.
const LINK_MINUTES: i32 = 10;

fn internal<E: std::fmt::Display>(e: E) -> Status {
    tracing::error!(error = %e, "telegram request failed");
    Status::INTERNAL_SERVER_ERROR
}

pub fn register(mut app: Router) -> Router {
    app = api::telegram(app, settings);
    app = api::update_telegram(app, update);
    app = api::disconnect_telegram(app, disconnect);
    app = api::create_telegram_link(app, create_link);
    app = api::test_telegram(app, test);
    app = api::telegram_bot(app, bot);
    app = api::set_telegram_bot(app, set_bot);
    api::remove_telegram_bot(app, remove_bot)
}

async fn view(pool: &PgPool, user: i64) -> Result<Json<api::TelegramSettings>> {
    let bot = db::bot(pool).await.map_err(internal)?;
    let account = db::account(pool, user).await.map_err(internal)?;
    Ok(Json(api::TelegramSettings {
        bot_username: bot.map(|b| b.username),
        account: account.map(|a| api::TelegramAccount {
            username: a.telegram_username,
            name: a.telegram_name,
            connected_at: a.connected_at,
            reachable: a.reachable,
            events: a.events,
            scope: a.scope,
        }),
        available_events: rules::EVENTS
            .iter()
            .map(|e| api::TelegramEvent {
                key: e.key.into(),
                group: e.group.into(),
                label: e.label.into(),
            })
            .collect(),
    }))
}

async fn settings(auth: Authorized<Session>) -> Result<Json<api::TelegramSettings>> {
    view(&auth.pool, auth.principal()?.user_id).await
}

async fn update(
    auth: Authorized<Session>,
    Json(input): Json<api::UpdateTelegram>,
) -> Result<Json<api::TelegramSettings>> {
    let user = auth.principal()?.user_id;
    let events = rules::selection(&input.events).ok_or(BAD)?;
    if !matches!(input.scope.as_str(), "own" | "projects") {
        return Err(BAD);
    }
    if !db::set_preferences(&auth.pool, user, &events, &input.scope)
        .await
        .map_err(internal)?
    {
        return Err(MISSING);
    }
    view(&auth.pool, user).await
}

async fn disconnect(auth: Authorized<Session>) -> Result<Status> {
    db::disconnect(&auth.pool, auth.principal()?.user_id)
        .await
        .map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

async fn create_link(auth: Authorized<Session>) -> Result<Json<api::TelegramLink>> {
    let user = auth.principal()?.user_id;
    let bot = db::bot(&auth.pool)
        .await
        .map_err(internal)?
        .ok_or(MISSING)?;
    auth.limit("telegram-link", &user.to_string()).await?;
    let token = bigit_crypto::token().map_err(internal)?;
    let expires_at = db::create_link(
        &auth.pool,
        user,
        &bigit_crypto::digest(token.expose_secret()),
        LINK_MINUTES,
    )
    .await
    .map_err(internal)?;
    Ok(Json(api::TelegramLink {
        url: format!(
            "https://t.me/{}?start={}",
            bot.username,
            token.expose_secret()
        ),
        expires_at,
    }))
}

async fn test(auth: Authorized<Session>) -> Result<Status> {
    let user = auth.principal()?.user_id;
    if !db::account(&auth.pool, user)
        .await
        .map_err(internal)?
        .is_some_and(|a| a.reachable)
    {
        return Err(MISSING);
    }
    auth.limit("telegram-test", &user.to_string()).await?;
    db::test(&auth.pool, user).await.map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

async fn bot_view(pool: &PgPool) -> Result<Json<api::TelegramBot>> {
    Ok(Json(api::TelegramBot {
        username: db::bot(pool).await.map_err(internal)?.map(|b| b.username),
        connected_accounts: db::connected(pool).await.map_err(internal)?,
    }))
}

async fn bot(auth: Authorized<AdminSudo>) -> Result<Json<api::TelegramBot>> {
    bot_view(&auth.pool).await
}

async fn set_bot(
    auth: Authorized<AdminSudo>,
    Json(input): Json<api::SetTelegramBot>,
) -> Result<Json<api::TelegramBot>> {
    let actor = auth.principal()?.user_id;
    let token = SecretString::from(input.token.trim().to_owned());
    if !rules::token_valid(token.expose_secret()) {
        return Err(BAD);
    }
    auth.limit("telegram-bot", &actor.to_string()).await?;
    let identity = rules::Bot::new()
        .map_err(internal)?
        .identify(&token)
        .await
        .map_err(|e| match e {
            rules::Error::Token => BAD,
            e => {
                // Never contains the token (bigit_core::telegram::Error).
                tracing::warn!(error = %e, "telegram bot not verified");
                Status::BAD_GATEWAY
            }
        })?;
    let sealed = master()
        .await?
        .seal_column(
            "telegram_bot",
            "token_enc",
            1,
            token.expose_secret().as_bytes(),
        )
        .map_err(internal)?;
    db::set_bot(
        &auth.pool,
        Some(actor),
        &sealed,
        identity.id,
        &identity.username,
    )
    .await
    .map_err(internal)?;
    bot_view(&auth.pool).await
}

async fn remove_bot(auth: Authorized<AdminSudo>) -> Result<Status> {
    db::remove_bot(&auth.pool, auth.principal()?.user_id)
        .await
        .map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use crate::{
        authorization_tests::request,
        identity::tests::{TestSession, signed_in},
    };
    use axum::body::to_bytes;
    use bigit_crypto::digest;
    use bigit_db::{PgPool, telegram as db};
    use serde_json::{Value, json};

    async fn call(
        pool: &PgPool,
        method: &str,
        path: &str,
        s: Option<&TestSession>,
        input: Value,
    ) -> (u16, Value) {
        let r = request(pool, method, path, s, None, input).await;
        let status = r.status().as_u16();
        let bytes = to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    const USER_ROUTES: [(&str, &str); 5] = [
        ("GET", "/user/telegram"),
        ("PUT", "/user/telegram"),
        ("DELETE", "/user/telegram"),
        ("POST", "/user/telegram/link"),
        ("POST", "/user/telegram/test"),
    ];

    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn authorization_matrix(pool: PgPool) {
        let user = signed_in(&pool, false, false).await;
        let sudo_user = signed_in(&pool, false, true).await;
        let admin = signed_in(&pool, true, false).await;
        let admin_sudo = signed_in(&pool, true, true).await;
        let choice = json!({"events":["push"],"scope":"own"});
        for (method, path) in USER_ROUTES {
            let (status, _) = call(&pool, method, path, None, choice.clone()).await;
            assert_eq!(status, 401, "anonymous {method} {path}");
        }
        for (method, input) in [
            ("GET", Value::Null),
            ("PUT", json!({"token":"not a token"})),
            ("DELETE", Value::Null),
        ] {
            let path = "/admin/telegram";
            let mut refused = Vec::new();
            for s in [None, Some(&user), Some(&sudo_user), Some(&admin)] {
                refused.push(call(&pool, method, path, s, input.clone()).await.0);
            }
            // As on every administrator route.
            let mut reference = Vec::new();
            for s in [None, Some(&user), Some(&sudo_user), Some(&admin)] {
                reference.push(
                    call(&pool, "GET", "/admin/settings", s, Value::Null)
                        .await
                        .0,
                );
            }
            assert_eq!(refused, reference, "{method} {path}");
            assert!(refused.iter().all(|s| (400..500).contains(s)));
            let expected = match method {
                "GET" => 200,
                "PUT" => 400,
                _ => 204,
            };
            let (status, _) = call(&pool, method, path, Some(&admin_sudo), input).await;
            assert_eq!(status, expected, "administrator {method}");
        }
        // Without a bot or a connected account.
        let (status, v) = call(&pool, "GET", "/user/telegram", Some(&user), Value::Null).await;
        assert_eq!(status, 200);
        assert!(v["bot_username"].is_null() && v["account"].is_null());
        assert!(v["available_events"].as_array().unwrap().len() > 20);
        for (method, path, expected) in [
            ("PUT", "/user/telegram", 404),
            ("POST", "/user/telegram/link", 404),
            ("POST", "/user/telegram/test", 404),
            ("DELETE", "/user/telegram", 204),
        ] {
            let (status, _) = call(&pool, method, path, Some(&user), choice.clone()).await;
            assert_eq!(status, expected, "{method} {path}");
        }
    }

    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn links_connect_once_and_choices_belong_to_the_user(pool: PgPool) {
        let admin = signed_in(&pool, true, true).await;
        let user = signed_in(&pool, false, false).await;
        let other = signed_in(&pool, false, false).await;
        db::set_bot(&pool, Some(admin.user_id), b"sealed", 77, "bigit_bot")
            .await
            .unwrap();
        let link = |s| {
            let pool = pool.clone();
            async move {
                let (status, v) =
                    call(&pool, "POST", "/user/telegram/link", Some(s), json!({})).await;
                assert_eq!(status, 200);
                let url = v["url"].as_str().unwrap().to_owned();
                url.strip_prefix("https://t.me/bigit_bot?start=")
                    .unwrap()
                    .to_owned()
            }
        };
        let chat = |chat_id| db::Chat {
            bot_id: 77,
            chat_id,
            username: Some("ann"),
            name: "Ann",
        };
        let defaults = bigit_core::telegram::defaults();
        let connect = |token: String, chat_id| {
            let (pool, defaults) = (pool.clone(), defaults.clone());
            async move {
                db::connect(&pool, &digest(&token), &chat(chat_id), &defaults)
                    .await
                    .unwrap()
                    .is_some()
            }
        };
        let first = link(&user).await;
        let second = link(&user).await;
        assert!(!connect(first, 5).await, "a new link replaces the old one");
        assert!(connect(second.clone(), 5).await);
        assert!(!connect(second, 5).await, "a link works once");
        let expired = link(&other).await;
        sqlx::query!("UPDATE telegram_links SET expires_at=now()-interval '1 second'")
            .execute(&pool)
            .await
            .unwrap();
        assert!(!connect(expired, 6).await);

        let put = |s, input| {
            let pool = pool.clone();
            async move { call(&pool, "PUT", "/user/telegram", Some(s), input).await }
        };
        let (status, v) = put(
            &user,
            json!({"events":["job_started","push"],"scope":"projects"}),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(v["account"]["events"], json!(["push", "job_started"]));
        assert_eq!(v["account"]["scope"], "projects");
        assert_eq!(v["account"]["username"], "ann");
        assert_eq!(v["account"]["reachable"], true);
        for bad in [
            json!({"events":["nope"],"scope":"own"}),
            json!({"events":[],"scope":"everyone"}),
        ] {
            assert_eq!(put(&user, bad).await.0, 400);
        }
        assert_eq!(put(&other, json!({"events":[],"scope":"own"})).await.0, 404);

        // Reconnecting keeps the choices; another account takes the chat over.
        assert!(connect(link(&user).await, 8).await);
        let events = |s| {
            let pool = pool.clone();
            async move {
                call(&pool, "GET", "/user/telegram", Some(s), Value::Null)
                    .await
                    .1["account"]
                    .clone()
            }
        };
        assert_eq!(
            events(&user).await["events"],
            json!(["push", "job_started"])
        );
        assert!(connect(link(&other).await, 8).await);
        assert!(events(&user).await.is_null());
        assert_eq!(events(&other).await["events"], json!(defaults));
        let (status, _) = call(
            &pool,
            "POST",
            "/user/telegram/test",
            Some(&other),
            json!({}),
        )
        .await;
        assert_eq!(status, 204);

        // A replaced bot cannot reach the old chats.
        db::set_bot(&pool, Some(admin.user_id), b"sealed", 78, "other_bot")
            .await
            .unwrap();
        assert_eq!(events(&other).await["reachable"], false);
        let (_, v) = call(&pool, "GET", "/admin/telegram", Some(&admin), Value::Null).await;
        assert_eq!(v, json!({"username":"other_bot","connected_accounts":0}));
        let (status, _) = call(&pool, "DELETE", "/user/telegram", Some(&other), Value::Null).await;
        assert_eq!(status, 204);
        assert!(events(&other).await.is_null());
    }
}

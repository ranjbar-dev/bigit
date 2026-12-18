//! HTTP contract for Telegram notifications (NOT-3): a user's connected account and
//! choices, and the administrator's bot.
use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, post, put},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

/// One kind of notification, in display order.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TelegramEvent {
    pub key: String,
    /// Heading the event is listed under.
    pub group: String,
    pub label: String,
}

/// The connected Telegram account and what it receives.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TelegramAccount {
    /// The public Telegram username, without `@`.
    pub username: Option<String>,
    pub name: String,
    pub connected_at: String,
    /// False when the bot was blocked or replaced: connect again to receive messages.
    pub reachable: bool,
    /// Keys of the events that are on.
    pub events: Vec<String>,
    /// Pushes, pipelines and jobs: `own`, or `projects` for everyone's in the projects the
    /// user is a member of.
    pub scope: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TelegramSettings {
    /// The instance's bot, or null when the administrator has not set one up.
    pub bot_username: Option<String>,
    pub account: Option<TelegramAccount>,
    /// Every event that can be turned on.
    pub available_events: Vec<TelegramEvent>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateTelegram {
    /// Every event that is on; the others are off.
    pub events: Vec<String>,
    /// `own` or `projects`
    pub scope: String,
}

/// A single-use link that opens the bot in Telegram and connects the account.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TelegramLink {
    pub url: String,
    pub expires_at: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TelegramBot {
    pub username: Option<String>,
    /// Users who connected an account to this bot.
    pub connected_accounts: i64,
}

#[derive(Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SetTelegramBot {
    /// The token from BotFather. Stored encrypted and never returned.
    pub token: String,
}

// Bind the documented path and verb to the same Axum registration.
macro_rules! endpoint {
    ($name:ident,$method:ident,$path:literal,$($spec:tt)*)=>{
        #[utoipa::path($method,path=$path,$($spec)*)]
        pub fn $name<H,T>(router:Router,handler:H)->Router
        where H:Handler<T,()>,T:'static {
            router.route($path,$method(handler))
        }
    }
}

endpoint!(
    telegram,
    get,
    "/api/v1/user/telegram",
    responses(
        (status = 200, body = TelegramSettings),
        (status = 401, description = "Session required")
    )
);
endpoint!(
    update_telegram,
    put,
    "/api/v1/user/telegram",
    request_body = UpdateTelegram,
    responses(
        (status = 200, body = TelegramSettings),
        (status = 400, description = "Unknown event or scope"),
        (status = 401, description = "Session required"),
        (status = 403, description = "Forbidden"),
        (
            status = 404,
            description = "No Telegram account is connected"
        )
    )
);
endpoint!(
    disconnect_telegram,
    delete,
    "/api/v1/user/telegram",
    responses(
        (
            status = 204,
            description = "Disconnected, or nothing was connected"
        ),
        (status = 401, description = "Session required"),
        (status = 403, description = "Forbidden")
    )
);
endpoint!(
    create_telegram_link,
    post,
    "/api/v1/user/telegram/link",
    responses(
        (
            status = 200,
            body = TelegramLink,
            description = "Valid for 10 minutes; replaces an earlier link"
        ),
        (status = 401, description = "Session required"),
        (status = 403, description = "Forbidden"),
        (
            status = 404,
            description = "The administrator has not set up a bot"
        ),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    test_telegram,
    post,
    "/api/v1/user/telegram/test",
    responses(
        (status = 204, description = "Queued"),
        (status = 401, description = "Session required"),
        (status = 403, description = "Forbidden"),
        (
            status = 404,
            description = "No reachable Telegram account is connected"
        ),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    telegram_bot,
    get,
    "/api/v1/admin/telegram",
    responses(
        (status = 200, body = TelegramBot),
        (
            status = 403,
            description = "Administrator in sudo mode required"
        )
    )
);
endpoint!(
    set_telegram_bot,
    put,
    "/api/v1/admin/telegram",
    request_body = SetTelegramBot,
    responses(
        (status = 200, body = TelegramBot),
        (
            status = 400,
            description = "Telegram does not accept the token"
        ),
        (
            status = 403,
            description = "Administrator in sudo mode required"
        ),
        (status = 429, description = "Rate limited"),
        (status = 502, description = "Telegram could not be reached")
    )
);
endpoint!(
    remove_telegram_bot,
    delete,
    "/api/v1/admin/telegram",
    responses(
        (
            status = 204,
            description = "Removed; no more messages are sent"
        ),
        (
            status = 403,
            description = "Administrator in sudo mode required"
        )
    )
);

#[derive(OpenApi)]
#[openapi(
    paths(
        telegram,
        update_telegram,
        disconnect_telegram,
        create_telegram_link,
        test_telegram,
        telegram_bot,
        set_telegram_bot,
        remove_telegram_bot
    ),
    components(schemas(
        TelegramEvent,
        TelegramAccount,
        TelegramSettings,
        UpdateTelegram,
        TelegramLink,
        TelegramBot,
        SetTelegramBot
    ))
)]
pub struct TelegramApi;

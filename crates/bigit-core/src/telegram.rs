//! Telegram notifications: the event catalogue users choose from, message formatting
//! (Telegram's HTML subset; every value is escaped), and a small Bot API client on
//! [`SafeClient`](crate::net::SafeClient).
use crate::notifications::{Action, Reason};

/// One kind of notification a user can turn on or off.
pub struct Event {
    /// Stable key, stored in `telegram_accounts.events`.
    pub key: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    /// On when an account is first connected.
    pub default: bool,
}

const fn on(key: &'static str, group: &'static str, label: &'static str) -> Event {
    Event {
        key,
        group,
        label,
        default: true,
    }
}
const fn off(key: &'static str, group: &'static str, label: &'static str) -> Event {
    Event {
        key,
        group,
        label,
        default: false,
    }
}

const REPOSITORY: &str = "Repository";
const PIPELINES: &str = "Pipelines";
const JOBS: &str = "Jobs";
const ISSUES: &str = "Issues";
const MERGE_REQUESTS: &str = "Merge requests";
const ACCOUNT: &str = "Account";

/// Every event, in display order. Keys are never reused or renamed.
pub const EVENTS: &[Event] = &[
    on("push", REPOSITORY, "Commits pushed to a branch"),
    on("tag_push", REPOSITORY, "Tag pushed or deleted"),
    on("pipeline_started", PIPELINES, "Pipeline started"),
    on("pipeline_succeeded", PIPELINES, "Pipeline succeeded"),
    on("pipeline_failed", PIPELINES, "Pipeline failed"),
    on("pipeline_canceled", PIPELINES, "Pipeline canceled"),
    // Per-job messages of a large pipeline are many: opt in.
    off("job_started", JOBS, "Job started"),
    off("job_succeeded", JOBS, "Job succeeded"),
    on("job_failed", JOBS, "Job failed"),
    off("job_canceled", JOBS, "Job canceled"),
    on("issue_opened", ISSUES, "Issue opened"),
    on("issue_closed", ISSUES, "Issue closed"),
    on("issue_reopened", ISSUES, "Issue reopened"),
    on("issue_assigned", ISSUES, "Issue assignees changed"),
    on("issue_comment", ISSUES, "New comment on an issue"),
    on(
        "merge_request_opened",
        MERGE_REQUESTS,
        "Merge request opened",
    ),
    on(
        "merge_request_merged",
        MERGE_REQUESTS,
        "Merge request merged",
    ),
    on(
        "merge_request_closed",
        MERGE_REQUESTS,
        "Merge request closed",
    ),
    on(
        "merge_request_reopened",
        MERGE_REQUESTS,
        "Merge request reopened",
    ),
    on(
        "merge_request_assigned",
        MERGE_REQUESTS,
        "Merge request assignees changed",
    ),
    on("merge_request_review", MERGE_REQUESTS, "Review requested"),
    on(
        "merge_request_approval",
        MERGE_REQUESTS,
        "Approval added or revoked",
    ),
    on(
        "merge_request_push",
        MERGE_REQUESTS,
        "New commits on a merge request",
    ),
    on(
        "merge_request_comment",
        MERGE_REQUESTS,
        "New comment on a merge request",
    ),
    on("mentioned", ACCOUNT, "Someone mentions you"),
    on(
        "security",
        ACCOUNT,
        "Security alerts, such as new sign-ins and credentials",
    ),
];

pub fn event(key: &str) -> Option<&'static Event> {
    EVENTS.iter().find(|e| e.key == key)
}

/// The events of a newly connected account.
pub fn defaults() -> Vec<String> {
    EVENTS
        .iter()
        .filter(|e| e.default)
        .map(|e| e.key.to_owned())
        .collect()
}

/// A selection in catalogue order without duplicates; `None` when a key is unknown.
pub fn selection(keys: &[String]) -> Option<Vec<String>> {
    if keys.len() > EVENTS.len() || keys.iter().any(|k| event(k).is_none()) {
        return None;
    }
    Some(
        EVENTS
            .iter()
            .filter(|e| keys.iter().any(|k| k == e.key))
            .map(|e| e.key.to_owned())
            .collect(),
    )
}

/// The events that cover one issue or merge request notification: what happened, and
/// `mentioned` when that is why the user hears about it. Either one turned on is enough.
pub fn noteable_events(
    issue: bool,
    action: Action,
    reason: Reason,
) -> (&'static str, &'static str) {
    let what = match (action, issue) {
        (Action::NewIssue, _) => "issue_opened",
        (Action::NewMergeRequest, _) => "merge_request_opened",
        (Action::NewNote, true) => "issue_comment",
        (Action::NewNote, false) => "merge_request_comment",
        (Action::Reassign, true) => "issue_assigned",
        (Action::Reassign, false) => "merge_request_assigned",
        (Action::ReviewRequested, _) => "merge_request_review",
        (Action::Close, true) => "issue_closed",
        (Action::Close, false) => "merge_request_closed",
        (Action::Reopen, true) => "issue_reopened",
        (Action::Reopen, false) => "merge_request_reopened",
        (Action::Merge, _) => "merge_request_merged",
        (Action::Approve | Action::Unapprove, _) => "merge_request_approval",
        (Action::Push, _) => "merge_request_push",
        (Action::NewMentions, _) => "mentioned",
    };
    let why = match reason {
        Reason::Mentioned => "mentioned",
        _ => what,
    };
    (what, why)
}

/// Telegram's limit is 4096 characters after entity parsing; messages stay well below.
const MAX_VALUE: usize = 300;

/// A value as one line of Telegram HTML: control characters become spaces, long values
/// are cut, and markup characters are escaped.
pub fn escape(value: &str) -> String {
    let mut out = String::new();
    for (n, c) in value.chars().enumerate() {
        if n == MAX_VALUE {
            out.push('…');
            break;
        }
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// `<a href="url">label</a>`, both escaped. The URL is never cut.
pub fn link(url: &str, label: &str) -> String {
    let url = url
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("<a href=\"{url}\">{}</a>", escape(label))
}

/// `123456789:AA…`, as BotFather issues them. Keeps anything else out of the request path.
pub fn token_valid(token: &str) -> bool {
    token.split_once(':').is_some_and(|(id, secret)| {
        (5..=20).contains(&id.len())
            && id.bytes().all(|b| b.is_ascii_digit())
            && (30..=100).contains(&secret.len())
            && secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

/// What a private message to the bot asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Command<'a> {
    /// `/start <token>` from the link on the settings page.
    Connect(&'a str),
    /// `/stop`
    Disconnect,
    Help,
}

pub fn command(text: &str) -> Command<'_> {
    let mut words = text.split_whitespace();
    // Telegram may append the bot's name: `/stop@bigit_bot`.
    let name = words
        .next()
        .map_or("", |w| w.split_once('@').map_or(w, |(n, _)| n));
    match (name, words.next()) {
        ("/start", Some(token)) if token.len() == 43 => Command::Connect(token),
        ("/stop", _) => Command::Disconnect,
        _ => Command::Help,
    }
}

#[cfg(feature = "net")]
pub use client::{Bot, Error, Identity, Message};

#[cfg(feature = "net")]
mod client {
    use crate::net::{Allowlist, SafeClient, client, target};
    use secrecy::{ExposeSecret, SecretString};
    use serde_json::{Value, json};
    use std::time::Duration;

    /// Seconds Telegram holds a `getUpdates` request open when there is nothing new.
    const POLL_SECONDS: u64 = 25;
    const CALL_TIMEOUT: Duration = Duration::from_secs(15);

    /// A failed call. Never carries the URL, which contains the bot token.
    #[derive(Debug, PartialEq, Eq, thiserror::Error)]
    pub enum Error {
        #[error("the bot token is not valid")]
        Token,
        /// The user blocked the bot, or the chat is gone.
        #[error("the chat cannot be reached")]
        Unreachable,
        #[error("rate limited for {0} seconds")]
        RateLimited(u64),
        /// Another process polls with the same token, or a webhook is set.
        #[error("another client is receiving this bot's updates")]
        Conflict,
        #[error("Telegram answered {0}")]
        Status(u16),
        #[error("Telegram could not be reached: {0}")]
        Transport(&'static str),
    }

    #[derive(Debug, PartialEq, Eq)]
    pub struct Identity {
        pub id: i64,
        pub username: String,
    }

    /// A text message somebody sent to the bot in a private chat.
    #[derive(Debug, PartialEq, Eq)]
    pub struct Message {
        pub chat_id: i64,
        pub username: Option<String>,
        pub name: String,
        pub text: String,
    }

    #[derive(Clone)]
    pub struct Bot {
        http: SafeClient,
        base: String,
    }

    impl Bot {
        /// The public Bot API. Redirects are refused: the token is part of the path.
        pub fn new() -> Result<Self, Error> {
            Self::at("https://api.telegram.org", Allowlist::default())
        }

        /// Another endpoint (tests).
        pub fn at(base: &str, allow: Allowlist) -> Result<Self, Error> {
            let limits = client::Limits {
                timeout: Duration::from_secs(POLL_SECONDS + 15),
                max_response_bytes: 4 * 1024 * 1024,
                max_redirects: 0,
                ..client::Limits::default()
            };
            Ok(Self {
                http: SafeClient::new(allow, limits, &[])
                    .map_err(|e| Error::Transport(e.class()))?,
                base: base.to_owned(),
            })
        }

        async fn call(
            &self,
            token: &SecretString,
            method: &str,
            body: &Value,
        ) -> Result<Value, Error> {
            if !super::token_valid(token.expose_secret()) {
                return Err(Error::Token);
            }
            let failed = |e: client::Error| Error::Transport(e.class());
            let url = target::parse(&format!(
                "{}/bot{}/{method}",
                self.base,
                token.expose_secret()
            ))
            .map_err(|e| Error::Transport(e.class()))?;
            let request = client::Request::post(url, body.to_string())
                .header("content-type", "application/json")
                .map_err(failed)?;
            let response = self.http.send(request).await.map_err(failed)?;
            let reply: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
            match response.status {
                200 if reply["ok"] == true => Ok(reply["result"].clone()),
                200 => Err(Error::Transport("protocol")),
                401 | 404 => Err(Error::Token),
                403 => Err(Error::Unreachable),
                400 if reply["description"]
                    .as_str()
                    .is_some_and(|d| d.contains("chat not found")) =>
                {
                    Err(Error::Unreachable)
                }
                409 => Err(Error::Conflict),
                429 => Err(Error::RateLimited(
                    reply["parameters"]["retry_after"].as_u64().unwrap_or(5),
                )),
                status => Err(Error::Status(status)),
            }
        }

        async fn quick(
            &self,
            token: &SecretString,
            method: &str,
            body: &Value,
        ) -> Result<Value, Error> {
            tokio::time::timeout(CALL_TIMEOUT, self.call(token, method, body))
                .await
                .unwrap_or(Err(Error::Transport("timeout")))
        }

        /// Checks the token, and removes a webhook set elsewhere, which would keep
        /// `getUpdates` from working.
        pub async fn identify(&self, token: &SecretString) -> Result<Identity, Error> {
            let me = self.quick(token, "getMe", &json!({})).await?;
            let (Some(id), Some(username)) = (me["id"].as_i64(), me["username"].as_str()) else {
                return Err(Error::Transport("protocol"));
            };
            self.quick(token, "deleteWebhook", &json!({})).await?;
            Ok(Identity {
                id,
                username: username.to_owned(),
            })
        }

        /// Sends Telegram HTML to a chat, without link previews.
        pub async fn send(&self, token: &SecretString, chat: i64, html: &str) -> Result<(), Error> {
            self.quick(
                token,
                "sendMessage",
                &json!({"chat_id": chat, "text": html, "parse_mode": "HTML",
                    "link_preview_options": {"is_disabled": true}}),
            )
            .await
            .map(drop)
        }

        /// Waits for updates after `last`. Returns the new last update id and the private
        /// text messages among them.
        pub async fn updates(
            &self,
            token: &SecretString,
            last: i64,
        ) -> Result<(i64, Vec<Message>), Error> {
            let updates = self
                .call(
                    token,
                    "getUpdates",
                    &json!({"offset": last + 1, "timeout": POLL_SECONDS, "limit": 50,
                        "allowed_updates": ["message"]}),
                )
                .await?;
            let mut newest = last;
            let mut messages = Vec::new();
            for update in updates.as_array().into_iter().flatten() {
                newest = newest.max(update["update_id"].as_i64().unwrap_or(0));
                let m = &update["message"];
                let (Some(chat_id), Some(text)) = (m["chat"]["id"].as_i64(), m["text"].as_str())
                else {
                    continue;
                };
                if m["chat"]["type"] != "private" || m["from"]["is_bot"] == true {
                    continue;
                }
                let name = [&m["from"]["first_name"], &m["from"]["last_name"]]
                    .into_iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ");
                messages.push(Message {
                    chat_id,
                    username: m["from"]["username"]
                        .as_str()
                        .map(|u| u.chars().take(64).collect()),
                    name: name.chars().filter(|c| !c.is_control()).take(128).collect(),
                    text: text.to_owned(),
                });
            }
            Ok((newest, messages))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_has_unique_keys_and_covers_every_notification() {
        let mut keys: Vec<_> = EVENTS.iter().map(|e| e.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), EVENTS.len());
        for action in Action::ALL {
            for issue in [true, false] {
                for reason in [Reason::Default, Reason::Mentioned, Reason::Assigned] {
                    let (what, why) = noteable_events(issue, action, reason);
                    assert!(event(what).is_some() && event(why).is_some());
                }
            }
        }
        assert!(defaults().contains(&"push".to_owned()));
        assert!(!defaults().contains(&"job_started".to_owned()));
        // Keys the database triggers write.
        for key in [
            "push",
            "tag_push",
            "pipeline_started",
            "pipeline_succeeded",
            "pipeline_failed",
            "pipeline_canceled",
            "job_started",
            "job_succeeded",
            "job_failed",
            "job_canceled",
            "security",
        ] {
            assert!(event(key).is_some(), "{key}");
        }
    }

    #[test]
    fn selections_are_checked_and_ordered() {
        let keys = |list: &[&str]| list.iter().map(|k| (*k).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            selection(&keys(&["job_failed", "push", "push"])),
            Some(keys(&["push", "job_failed"]))
        );
        assert_eq!(selection(&[]), Some(vec![]));
        assert_eq!(selection(&keys(&["push", "nope"])), None);
    }

    #[test]
    fn values_cannot_add_markup() {
        assert_eq!(escape("<b>&\"\n"), "&lt;b&gt;&amp;&quot; ");
        assert_eq!(escape(&"é".repeat(400)).chars().count(), MAX_VALUE + 1);
        assert_eq!(
            link("https://x.test/?a=1&b=\"", "a<b"),
            "<a href=\"https://x.test/?a=1&amp;b=&quot;\">a&lt;b</a>"
        );
    }

    #[test]
    fn tokens_and_commands() {
        let secret = "A".repeat(35);
        assert!(token_valid(&format!("123456789:{secret}")));
        for bad in ["", "123456789", "abc:def", "123456789:short"] {
            assert!(!token_valid(bad));
        }
        assert!(!token_valid(&format!("123456789:{secret}/../x")));
        let link = "t".repeat(43);
        assert_eq!(command(&format!("/start {link}")), Command::Connect(&link));
        assert_eq!(command("/start"), Command::Help);
        assert_eq!(command("/start short"), Command::Help);
        assert_eq!(command("/stop@bigit_bot"), Command::Disconnect);
        assert_eq!(command("hello"), Command::Help);
        assert_eq!(command(""), Command::Help);
    }
}

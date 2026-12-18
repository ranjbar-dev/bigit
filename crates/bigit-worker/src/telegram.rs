//! Telegram notifications (NOT-3).
//!
//! * `telegram_event`: one per push, pipeline or job change (queued by database triggers);
//!   becomes one `telegram_send` job per recipient.
//! * `telegram_send`: checks account, access and choice again, renders and sends.
//! * The poller receives what people write to the bot (`getUpdates`), so BiGit needs no
//!   public endpoint for Telegram. `/start <link>` connects an account, `/stop` disconnects.
//!
//! Messages leave the instance, so they carry names, titles and links only: never comment
//! or description text, and not the title of a confidential issue.
use super::Worker;
use bigit_core::notifications::{self as rules, Action, Level, Reason};
use bigit_core::telegram::{self as tg, Command, Error, Message, escape, link};
use bigit_db::{
    Job,
    identity::{Limit, throttle},
    notifications::{self as store, Fanout, Recipient},
    telegram as db,
};
use bigit_mail::origin;
use secrecy::SecretString;
use std::time::Duration;

/// Finished jobs are kept this long.
const RETENTION_DAYS: i32 = 7;
/// Changed refs listed in one push message.
const LISTED_REFS: usize = 5;
/// The longest Telegram rate limit waited out inside a job; longer ones retry the job.
const MAX_WAIT: u64 = 20;
/// Messages one chat may send the bot per minute before they are ignored.
const CHAT_LIMIT: Limit = Limit {
    max: 20,
    window_seconds: 60,
};

fn duration(seconds: Option<i32>) -> String {
    match seconds {
        Some(s) if s >= 3600 => format!(" in {} h {} min", s / 3600, s % 3600 / 60),
        Some(s) if s >= 60 => format!(" in {} min {} s", s / 60, s % 60),
        Some(s) if s >= 0 => format!(" in {s} s"),
        _ => String::new(),
    }
}

/// The icon and verb of a pipeline or job event.
fn outcome(event: &str) -> Option<(&'static str, &'static str)> {
    Some(match event.split_once('_')?.1 {
        "started" => ("▶️", "started"),
        "succeeded" => ("✅", "succeeded"),
        "failed" => ("❌", "failed"),
        "canceled" => ("🚫", "was canceled"),
        _ => return None,
    })
}

fn deed(action: Action) -> (&'static str, &'static str) {
    match action {
        Action::NewIssue | Action::NewMergeRequest => ("🆕", "opened"),
        Action::NewNote => ("💬", "commented on"),
        Action::Reassign => ("👤", "changed the assignees of"),
        Action::ReviewRequested => ("👀", "requested a review on"),
        Action::Close => ("🔒", "closed"),
        Action::Reopen => ("🔓", "reopened"),
        Action::Merge => ("🎉", "merged"),
        Action::Approve => ("👍", "approved"),
        Action::Unapprove => ("↩️", "revoked approval for"),
        Action::Push => ("⬆️", "pushed new commits to"),
        Action::NewMentions => ("📣", "mentioned you in"),
    }
}

/// A push message about the branches (or with `tags` the tags) it changed.
fn push_text(p: &db::Push, tags: bool) -> Option<String> {
    let prefix = if tags { "refs/tags/" } else { "refs/heads/" };
    let zero = |sha: &str| sha.bytes().all(|b| b == b'0');
    let base = format!("{}/{}", origin(), p.project_path);
    let lines: Vec<String> = p
        .updates
        .as_array()?
        .iter()
        .filter_map(|u| {
            let name = escape(u["ref_name"].as_str()?.strip_prefix(prefix)?);
            let (old, new) = (u["old_sha"].as_str()?, u["new_sha"].as_str()?);
            let commit = link(&format!("{base}/-/commit/{new}"), new.get(..8)?);
            Some(match (zero(old), zero(new)) {
                (_, true) => format!("<b>{name}</b> deleted"),
                (true, _) => format!("<b>{name}</b> created at {commit}"),
                _ => format!("<b>{name}</b> updated to {commit}"),
            })
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    let mut text = format!(
        "{} {} pushed to {}\n{}",
        if tags { "🏷" } else { "⬆️" },
        escape(p.actor.as_deref().unwrap_or("Someone")),
        link(&base, &p.project_path),
        lines[..lines.len().min(LISTED_REFS)].join("\n")
    );
    if lines.len() > LISTED_REFS {
        text.push_str(&format!("\nand {} more", lines.len() - LISTED_REFS));
    }
    Some(text)
}

fn invalid() -> anyhow::Error {
    anyhow::anyhow!("invalid telegram job")
}

impl Worker {
    pub(crate) async fn telegram_event(&self, job: &Job) -> anyhow::Result<()> {
        db::fan_out(&self.pool, job.id, &job.payload).await?;
        Ok(())
    }

    /// The Telegram side of an issue or merge request fan-out: same recipients as the email.
    pub(crate) async fn telegram_noteable(
        &self,
        job: &Job,
        f: &Fanout,
        action: Action,
        chosen: &[(i64, Reason)],
    ) -> anyhow::Result<()> {
        let wanted: Vec<db::Wanted<'_>> = chosen
            .iter()
            .map(|(user, reason)| {
                let (event, also) = tg::noteable_events(f.target_type == "issue", action, *reason);
                db::Wanted {
                    user_id: *user,
                    reason: reason.as_str(),
                    event,
                    also,
                }
            })
            .collect();
        db::fan_out_noteable(&self.pool, job.id, f, &wanted).await?;
        Ok(())
    }

    /// The message of a queued job, or `None` when there is nothing (left) to say or the
    /// recipient may no longer see it.
    async fn telegram_text(&self, job: &Job, user: i64) -> anyhow::Result<Option<String>> {
        let data = &job.payload;
        let event = data["event"].as_str().unwrap_or_default();
        let id = || data["object_id"].as_i64().ok_or_else(invalid);
        Ok(match data["type"].as_str() {
            Some("test") => Some(format!(
                "👋 This is a test message from BiGit on {}. Notifications work.",
                escape(&bigit_mail::notification::host())
            )),
            Some("alert") => data["alert"]
                .as_str()
                .and_then(bigit_mail::alert)
                .map(|(subject, text)| format!("🔐 <b>{}</b>\n{}", escape(subject), escape(text))),
            Some("pipeline") => {
                let id = id()?;
                let (Some(p), Some((icon, verb))) =
                    (db::pipeline(&self.pool, user, id).await?, outcome(event))
                else {
                    return Ok(None);
                };
                let time = if event == "pipeline_started" {
                    String::new()
                } else {
                    duration(p.duration_s)
                };
                let url = format!("{}/{}/-/pipelines/{id}", origin(), p.project_path);
                let mut text = format!(
                    "{icon} {} {verb}{time}\n{} · {}",
                    link(&url, &format!("Pipeline #{}", p.iid)),
                    escape(&p.project_path),
                    escape(&p.ref_name)
                );
                if !p.commit_title.is_empty() {
                    text.push_str(&format!("\n{}", escape(&p.commit_title)));
                }
                if let Some(actor) = &p.actor {
                    text.push_str(&format!("\nby {}", escape(actor)));
                }
                Some(text)
            }
            Some("job") => {
                let id = id()?;
                let (Some(j), Some((icon, verb))) =
                    (db::ci_job(&self.pool, user, id).await?, outcome(event))
                else {
                    return Ok(None);
                };
                let time = if event == "job_started" {
                    String::new()
                } else {
                    duration(j.duration_s)
                };
                let allowed = if event == "job_failed" && j.allow_failure {
                    " (allowed to fail)"
                } else {
                    ""
                };
                let url = format!("{}/{}/-/jobs/{id}", origin(), j.project_path);
                Some(format!(
                    "{icon} Job {} {verb}{time}{allowed}\n{} · {}\nStage {}, pipeline #{}",
                    link(&url, &j.name),
                    escape(&j.project_path),
                    escape(&j.ref_name),
                    escape(&j.stage),
                    j.pipeline_iid
                ))
            }
            Some("push") => db::push(&self.pool, user, id()?)
                .await?
                .and_then(|p| push_text(&p, event == "tag_push")),
            Some("noteable") => self.telegram_noteable_text(data, user).await?,
            _ => return Err(invalid()),
        })
    }

    async fn telegram_noteable_text(
        &self,
        data: &serde_json::Value,
        user: i64,
    ) -> anyhow::Result<Option<String>> {
        let field = |name: &str| data[name].as_i64().ok_or_else(invalid);
        let target_type = match data["target_type"].as_str() {
            Some(t @ ("issue" | "mr")) => t,
            _ => return Err(invalid()),
        };
        let action = data["action"]
            .as_str()
            .and_then(Action::parse)
            .ok_or_else(invalid)?;
        let reason = data["reason"]
            .as_str()
            .and_then(Reason::parse)
            .ok_or_else(invalid)?;
        let recipient = Recipient {
            user_id: user,
            actor: field("actor_id")?,
            project_id: field("project_id")?,
            target_type,
            target_id: field("target_id")?,
            note_id: data["note_id"].as_i64(),
        };
        // Access, account state and the target are checked now, not at enqueue time.
        let Some(d) = store::delivery(&self.pool, &recipient).await? else {
            return Ok(None);
        };
        let Some(level) = Level::parse(&d.level) else {
            return Ok(None);
        };
        if !rules::still_wanted(level, d.subscribed, reason)
            || (action == Action::NewNote && d.note.is_none())
        {
            return Ok(None);
        }
        let issue = target_type == "issue";
        let (noun, sigil, path) = if issue {
            ("issue", '#', "issues")
        } else {
            ("merge request", '!', "merge_requests")
        };
        let mut url = format!("{}/{}/-/{path}/{}", origin(), d.project_path, d.iid);
        if let Some(note) = recipient.note_id.filter(|_| action == Action::NewNote) {
            url.push_str(&format!("#note_{note}"));
        }
        let title = if issue && db::confidential(&self.pool, recipient.target_id).await? {
            "(confidential)".to_owned()
        } else {
            escape(&d.title)
        };
        let (icon, verb) = deed(action);
        let mention = if reason == Reason::Mentioned && action != Action::NewMentions {
            " and mentioned you"
        } else {
            ""
        };
        Ok(Some(format!(
            "{icon} {} {verb} {noun} {}{mention}\n<b>{title}</b>\n{}",
            escape(&d.actor_name),
            link(&url, &format!("{sigil}{}", d.iid)),
            escape(&d.project_path)
        )))
    }

    fn telegram_token(&self, sealed: &[u8]) -> anyhow::Result<SecretString> {
        let token = self
            .key
            .open_column("telegram_bot", "token_enc", 1, sealed)?;
        Ok(String::from_utf8(token)
            .map_err(|_| anyhow::anyhow!("invalid bot token"))?
            .into())
    }

    /// Send one queued message, if it is still wanted and allowed.
    pub(crate) async fn telegram_send(&self, job: &Job) -> anyhow::Result<()> {
        let data = &job.payload;
        let user = data["user_id"].as_i64().ok_or_else(invalid)?;
        let events: Vec<String> = [&data["event"], &data["also"]]
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        let Some(to) = db::destination(&self.pool, user, &events).await? else {
            return Ok(());
        };
        let Some(text) = self.telegram_text(job, user).await? else {
            return Ok(());
        };
        let token = self.telegram_token(&to.token_enc)?;
        let mut sent = self.telegram.send(&token, to.chat_id, &text).await;
        if let Err(Error::RateLimited(wait)) = sent
            && wait <= MAX_WAIT
        {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            sent = self.telegram.send(&token, to.chat_id, &text).await;
        }
        match sent {
            Ok(()) => Ok(()),
            Err(Error::Unreachable) => {
                db::unreachable(&self.pool, user, to.chat_id).await?;
                Ok(())
            }
            Err(e) => {
                tracing::warn!(id = job.id, error = %e, "telegram message not sent");
                Err(e.into())
            }
        }
    }

    /// Receive and answer what people wrote to the bot. `Ok(false)` without a bot.
    pub(crate) async fn telegram_poll(&self) -> anyhow::Result<bool> {
        let Some(bot) = db::bot(&self.pool).await? else {
            return Ok(false);
        };
        let token = self.telegram_token(&bot.token_enc)?;
        let (last, messages) = self.telegram.updates(&token, bot.last_update_id).await?;
        for m in &messages {
            if let Some(reply) = self.telegram_message(bot.bot_id, m).await?
                && let Err(e) = self.telegram.send(&token, m.chat_id, &reply).await
            {
                tracing::warn!(error = %e, "telegram reply not sent");
            }
        }
        if last > bot.last_update_id {
            db::processed(&self.pool, bot.bot_id, last).await?;
        }
        Ok(true)
    }

    async fn telegram_message(&self, bot_id: i64, m: &Message) -> anyhow::Result<Option<String>> {
        let key = bigit_crypto::digest(&format!("telegram-chat|{}", m.chat_id));
        let window = throttle(&self.pool, &format!("{key:x?}"), CHAT_LIMIT).await?;
        if !window.allowed {
            return Ok(None);
        }
        let settings = link(
            &format!("{}/-/profile/telegram", origin()),
            "BiGit settings",
        );
        Ok(Some(match tg::command(&m.text) {
            Command::Connect(code) => {
                let chat = db::Chat {
                    bot_id,
                    chat_id: m.chat_id,
                    username: m.username.as_deref(),
                    name: &m.name,
                };
                let hash = bigit_crypto::digest(code);
                match db::connect(&self.pool, &hash, &chat, &tg::defaults()).await? {
                    Some(username) => format!(
                        "✅ Connected to the BiGit account <b>@{}</b>.\nChoose what you hear about \
                         in your {settings}. Send /stop to disconnect.",
                        escape(&username)
                    ),
                    None => format!(
                        "This link has expired or was already used. Create a new one in your {settings}."
                    ),
                }
            }
            Command::Disconnect => {
                if db::disconnect_chat(&self.pool, bot_id, m.chat_id).await? {
                    format!(
                        "Disconnected. BiGit won’t send notifications here any more. You can \
                         connect again in your {settings}."
                    )
                } else {
                    "This chat isn’t connected to a BiGit account.".into()
                }
            }
            Command::Help => format!(
                "This bot sends BiGit notifications. To connect your account, select \
                 <b>Connect Telegram</b> in your {settings}. Send /stop to disconnect."
            ),
        }))
    }

    pub(crate) async fn telegram_poller(&self) -> anyhow::Result<()> {
        loop {
            let pause = tokio::select! {
                _=tokio::signal::ctrl_c()=>return Ok(()),
                polled=self.telegram_poll()=>match polled {
                    Ok(true) => Duration::ZERO,
                    Ok(false) => Duration::from_secs(10),
                    Err(e) => {
                        // Never contains the token (bigit_core::telegram::Error).
                        tracing::warn!(error = %e, "telegram updates not received");
                        Duration::from_secs(15)
                    }
                }
            };
            tokio::select! {
                _=tokio::signal::ctrl_c()=>return Ok(()),
                _=tokio::time::sleep(pause)=>{}
            }
        }
    }

    pub(crate) async fn prune_telegram(&self) -> anyhow::Result<u64> {
        Ok(db::prune(&self.pool, RETENTION_DAYS).await?)
    }

    /// Queue the Telegram copy of a security email.
    pub(crate) async fn telegram_alert(
        &self,
        job: &Job,
        user: i64,
        event: &str,
    ) -> anyhow::Result<()> {
        if event != "telegram_connected" && bigit_mail::alert(event).is_some() {
            db::alert(&self.pool, job.id, user, event).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod unit {
    use super::*;
    use serde_json::json;

    #[test]
    fn push_messages_list_refs_and_escape_names() {
        let sha = |c: &str| c.repeat(40);
        let mut updates = vec![
            json!({"ref_name":"refs/heads/<b>","old_sha":sha("a"),"new_sha":sha("b")}),
            json!({"ref_name":"refs/heads/new","old_sha":sha("0"),"new_sha":sha("c")}),
            json!({"ref_name":"refs/heads/old","old_sha":sha("d"),"new_sha":sha("0")}),
            json!({"ref_name":"refs/tags/v1","old_sha":sha("0"),"new_sha":sha("e")}),
        ];
        let push = |updates: &[serde_json::Value]| db::Push {
            project_path: "team/app".into(),
            actor: Some("Ann & Co".into()),
            updates: json!(updates),
        };
        let text = push_text(&push(&updates), false).unwrap();
        assert!(text.contains("Ann &amp; Co pushed to "));
        assert!(text.contains("<b>&lt;b&gt;</b> updated to "));
        assert!(text.contains("<b>new</b> created at ") && text.contains("<b>old</b> deleted"));
        assert!(!text.contains("v1"));
        let tags = push_text(&push(&updates), true).unwrap();
        assert!(tags.contains("<b>v1</b> created at ") && !tags.contains("old"));
        updates.truncate(1);
        assert_eq!(push_text(&push(&updates), true), None);
        let many = vec![updates[0].clone(); 8];
        assert!(
            push_text(&push(&many), false)
                .unwrap()
                .ends_with("and 3 more")
        );
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(duration(Some(42)), " in 42 s");
        assert_eq!(duration(Some(125)), " in 2 min 5 s");
        assert_eq!(duration(Some(3720)), " in 1 h 2 min");
        assert_eq!(duration(None), "");
    }
}

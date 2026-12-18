//! Issue and merge request notifications: the fan-out job picks recipients (GitLab's
//! recipient rules in `bigit_core::notifications`) and queues one email job per recipient;
//! each email job re-checks access, account state and preferences before it renders and
//! sends. Nothing is sent to a user who can no longer read the target.
use super::Worker;
use bigit_core::notifications::{self as rules, Action, Involvement, Level, Reason};
use bigit_db::{
    Job,
    notifications::{self as store, Fanout, Recipient},
};
use bigit_mail::notification::Notification;
use std::time::{SystemTime, UNIX_EPOCH};

/// How long an emailed unsubscribe link stays valid.
const UNSUBSCRIBE_SECONDS: i64 = 60 * 86400;

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Who gets an email for `f`, with the reason, among the candidates.
pub(crate) fn choose(
    f: &Fanout,
    action: Action,
    candidates: &[store::Candidate],
) -> Vec<(i64, Reason)> {
    let names_assignees = matches!(
        action,
        Action::NewIssue | Action::NewMergeRequest | Action::Reassign
    );
    candidates
        .iter()
        .filter_map(|c| {
            let level = Level::parse(&c.level)?;
            let u = c.user_id;
            let assigned = names_assignees && f.assigned.contains(&u);
            let review_requested = f.reviewers.contains(&u);
            let who = Involvement {
                participant: c.participant,
                watcher: c.watcher,
                mentioned: f.mentioned.contains(&u)
                    || assigned
                    || review_requested
                    || f.previous.contains(&u),
                assigned,
                review_requested,
                subscribed: c.subscribed,
            };
            rules::decide(level, action, &who).map(|r| (u, r))
        })
        .collect()
}

impl Worker {
    /// Expand a `notify` job into per-recipient email jobs. Safe to retry: recipients
    /// queued by an earlier attempt are not queued again.
    pub(crate) async fn fan_out(&self, job: &Job) -> anyhow::Result<()> {
        let f = Fanout::from_payload(&job.payload)
            .ok_or_else(|| anyhow::anyhow!("invalid notification"))?;
        let action =
            Action::parse(&f.action).ok_or_else(|| anyhow::anyhow!("unknown notification"))?;
        let candidates = store::candidates(
            &self.pool,
            &f,
            action.includes_participants(),
            action.includes_watchers(),
        )
        .await?;
        let chosen = choose(&f, action, &candidates);
        if chosen.is_empty() {
            return Ok(());
        }
        let list: Vec<(i64, &str)> = chosen.iter().map(|(u, r)| (*u, r.as_str())).collect();
        store::fan_out(&self.pool, job.id, &f, &list).await?;
        self.telegram_noteable(job, &f, action, &chosen).await?;
        Ok(())
    }

    /// Send one notification email, if it is still wanted and allowed.
    pub(crate) async fn notification(&self, job: &Job) -> anyhow::Result<()> {
        let data = &job.payload;
        let field = |name: &str| {
            data[name]
                .as_i64()
                .ok_or_else(|| anyhow::anyhow!("invalid notification"))
        };
        let target_type = match data["target_type"].as_str() {
            Some(t @ ("issue" | "mr")) => t,
            _ => anyhow::bail!("invalid notification"),
        };
        let action = data["action"]
            .as_str()
            .and_then(Action::parse)
            .ok_or_else(|| anyhow::anyhow!("invalid notification"))?;
        let reason = data["reason"]
            .as_str()
            .and_then(Reason::parse)
            .ok_or_else(|| anyhow::anyhow!("invalid notification"))?;
        let recipient = Recipient {
            user_id: field("user_id")?,
            actor: field("actor_id")?,
            project_id: field("project_id")?,
            target_type,
            target_id: field("target_id")?,
            note_id: data["note_id"].as_i64(),
        };
        // Access, account state and the target are checked now, not at enqueue time.
        let Some(d) = store::delivery(&self.pool, &recipient).await? else {
            return Ok(());
        };
        let Some(level) = Level::parse(&d.level) else {
            return Ok(());
        };
        if !rules::still_wanted(level, d.subscribed, reason) {
            return Ok(());
        }
        let text = match action {
            Action::NewNote => match d.note.as_deref() {
                Some(note) => Some(note),
                // The note was deleted meanwhile.
                None => return Ok(()),
            },
            a if a.quotes_text() => Some(d.description.as_str()),
            _ => None,
        };
        let token = self.key.seal_unsubscribe(
            recipient.user_id,
            target_type,
            recipient.target_id,
            now().saturating_add(UNSUBSCRIBE_SECONDS),
        )?;
        let branches = match (action, &d.source_branch, &d.target_branch) {
            (Action::NewMergeRequest, Some(s), Some(t)) => Some((s.as_str(), t.as_str())),
            _ => None,
        };
        let message = self.mailer.notification(
            &d.email,
            &Notification {
                job_id: job.id,
                action,
                reason,
                target_type,
                target_id: recipient.target_id,
                iid: d.iid,
                title: &d.title,
                project_id: recipient.project_id,
                project_name: &d.project_name,
                project_path: &d.project_path,
                actor_name: &d.actor_name,
                actor_username: &d.actor_username,
                note_id: recipient.note_id.filter(|_| action == Action::NewNote),
                text,
                branches,
                unsubscribe: &token,
            },
        )?;
        self.mailer.deliver(message).await?;
        Ok(())
    }
}

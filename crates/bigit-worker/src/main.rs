#![forbid(unsafe_code)]
use bigit_core::config::Config;
use bigit_crypto::{MasterKey, digest};
use bigit_db::{Job, PgPool, identity};
use bigit_mail::Mailer;
use secrecy::ExposeSecret;
use std::time::Duration;

mod notify;
mod pipeline;
#[cfg(test)]
mod tests;
mod webhooks;

/// Job kinds of the mail loop.
const KINDS: [&str; 2] = ["send_email", "notify"];
/// Job kinds of the webhook loops (outbound HTTP must not hold up e-mail).
const HOOK_KINDS: [&str; 2] = ["webhook_event", "deliver_webhook"];
/// Concurrent webhook loops.
const HOOK_LOOPS: usize = 4;

struct Worker {
    pool: PgPool,
    mailer: Mailer,
    key: MasterKey,
    http: bigit_core::net::SafeClient,
}

impl Worker {
    async fn email(&self, job: &Job) -> anyhow::Result<()> {
        let data = &job.payload;
        let event = data["event"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("invalid event"))?;
        if event == "notification" {
            self.notification(job).await?;
        } else if event == "pipeline" {
            self.pipeline(job).await?;
        } else if event == "confirm_email" {
            let user = data["user_id"]
                .as_i64()
                .ok_or_else(|| anyhow::anyhow!("invalid user id"))?;
            let nonce = data["nonce"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("invalid nonce"))?;
            let token = self.key.email_token(nonce)?;
            if let Some(address) =
                bigit_db::profile::destination(&self.pool, user, &digest(token.expose_secret()))
                    .await?
            {
                self.mailer.send(&address, event, Some(&token)).await?;
            }
        } else if event == "email_changed" {
            let recipient = data["recipient"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("missing recipient"))?;
            let email = self.key.previous_address(job.id, recipient)?;
            self.mailer.send(email.expose_secret(), event, None).await?;
        } else if event == "reset" {
            let nonce = data["nonce"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("invalid nonce"))?;
            let id = data["reset_id"]
                .as_i64()
                .ok_or_else(|| anyhow::anyhow!("invalid reset id"))?;
            let token = self.key.reset_token(nonce)?;
            if let Some(email) =
                identity::reset_address(&self.pool, id, &digest(token.expose_secret())).await?
            {
                self.mailer.send(&email, event, Some(&token)).await?;
            }
        } else if event == "invitation" {
            let nonce = data["nonce"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("invalid nonce"))?;
            let id = data["invite_id"]
                .as_i64()
                .ok_or_else(|| anyhow::anyhow!("invalid invitation id"))?;
            let token = self.key.invite_token(nonce)?;
            if let Some(email) =
                identity::invitation_address(&self.pool, id, &digest(token.expose_secret())).await?
            {
                self.mailer.send(&email, event, Some(&token)).await?;
            }
        } else {
            let user_id = data["user_id"]
                .as_i64()
                .ok_or_else(|| anyhow::anyhow!("invalid user id"))?;
            if event == "token_expiry" {
                let token_id = data["token_id"]
                    .as_i64()
                    .ok_or_else(|| anyhow::anyhow!("invalid token id"))?;
                if !bigit_db::tokens::active(&self.pool, user_id, token_id).await? {
                    return Ok(());
                }
            }
            let user = identity::account(&self.pool, user_id).await?;
            self.mailer.send(&user.email, event, None).await?;
        }
        Ok(())
    }

    async fn handle(&self, job: &Job) -> anyhow::Result<()> {
        match job.kind.as_str() {
            "notify" => self.fan_out(job).await,
            "webhook_event" => self.webhook_event(job).await,
            "deliver_webhook" => self.deliver_webhook(job).await,
            _ => self.email(job).await,
        }
    }

    /// Claim and run one due job of `kinds`. `Ok(false)` when nothing is due.
    async fn step(&self, worker: &str, kinds: &[String]) -> anyhow::Result<bool> {
        let Some(job) = bigit_db::claim(&self.pool, worker, kinds).await? else {
            return Ok(false);
        };
        let success = matches!(
            tokio::time::timeout(Duration::from_secs(55), self.handle(&job)).await,
            Ok(Ok(()))
        );
        if !success {
            tracing::warn!(id = job.id, kind = %job.kind, "job failed");
        }
        if !bigit_db::finish(&self.pool, &job, success).await? {
            tracing::warn!(id = job.id, "lost job lease");
        }
        Ok(true)
    }

    async fn run_loop(&self, worker: String, kinds: &[&str]) -> anyhow::Result<()> {
        let kinds: Vec<String> = kinds.iter().map(|k| (*k).to_owned()).collect();
        loop {
            if !self.step(&worker, &kinds).await? {
                tokio::select! {
                    _=tokio::signal::ctrl_c()=>return Ok(()),
                    _=tokio::time::sleep(Duration::from_secs(2))=>{}
                }
            }
        }
    }

    /// Hourly housekeeping: the webhook delivery log retention.
    async fn housekeeping(&self) -> anyhow::Result<()> {
        loop {
            match self.prune_deliveries().await {
                Ok(n) if n > 0 => tracing::info!(deleted = n, "webhook delivery log pruned"),
                Ok(_) => {}
                Err(_) => tracing::warn!("webhook delivery log pruning failed"),
            }
            tokio::select! {
                _=tokio::signal::ctrl_c()=>return Ok(()),
                _=tokio::time::sleep(Duration::from_secs(3600))=>{}
            }
        }
    }

    async fn run(self: std::sync::Arc<Self>) -> anyhow::Result<()> {
        let id = std::process::id();
        let mut tasks = tokio::task::JoinSet::new();
        let me = self.clone();
        tasks.spawn(async move { me.run_loop(id.to_string(), &KINDS).await });
        for n in 0..HOOK_LOOPS {
            let me = self.clone();
            tasks.spawn(async move { me.run_loop(format!("{id}-hooks-{n}"), &HOOK_KINDS).await });
        }
        let me = self.clone();
        tasks.spawn(async move { me.housekeeping().await });
        while let Some(result) = tasks.join_next().await {
            result??;
        }
        Ok(())
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    bigit_core::init_logging();
    let config = tokio::task::spawn_blocking(Config::load).await??;
    let pool = bigit_db::connect(&config.database_url)
        .await
        .map_err(|_| anyhow::anyhow!("database connection failed"))?;
    let worker = std::sync::Arc::new(Worker {
        pool,
        mailer: tokio::task::spawn_blocking(Mailer::load).await??,
        key: MasterKey::load().await?,
        http: webhooks::client()?,
    });
    worker
        .run()
        .await
        .map_err(|_| anyhow::anyhow!("queue unavailable"))
}

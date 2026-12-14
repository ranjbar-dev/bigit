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

/// Job kinds this worker runs.
const KINDS: [&str; 2] = ["send_email", "notify"];

struct Worker {
    pool: PgPool,
    mailer: Mailer,
    key: MasterKey,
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
            _ => self.email(job).await,
        }
    }

    /// Claim and run one due job. `Ok(false)` when the queue has nothing due.
    async fn step(&self, worker: &str) -> anyhow::Result<bool> {
        let kinds = KINDS.map(str::to_owned);
        let Some(job) = bigit_db::claim(&self.pool, worker, &kinds).await? else {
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

    async fn run(&self) -> anyhow::Result<()> {
        let worker = std::process::id().to_string();
        loop {
            if !self.step(&worker).await? {
                tokio::select! {
                    _=tokio::signal::ctrl_c()=>return Ok(()),
                    _=tokio::time::sleep(Duration::from_secs(2))=>{}
                }
            }
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    bigit_core::init_logging();
    let config = tokio::task::spawn_blocking(Config::load).await??;
    let pool = bigit_db::connect(&config.database_url)
        .await
        .map_err(|_| anyhow::anyhow!("database connection failed"))?;
    let worker = Worker {
        pool,
        mailer: tokio::task::spawn_blocking(Mailer::load).await??,
        key: MasterKey::load().await?,
    };
    worker
        .run()
        .await
        .map_err(|_| anyhow::anyhow!("queue unavailable"))
}

#![forbid(unsafe_code)]
use bigit_core::config::Config;
use bigit_db::{Job, PgPool};
use std::{collections::HashMap, time::Duration};

type Handler = fn(JobContext<'_>) -> std::pin::Pin<Box<dyn Future<Output = bool> + Send + '_>>;
struct JobContext<'a> {
    _job: &'a Job,
    _pool: &'a PgPool,
}

async fn run(pool: &PgPool, handlers: HashMap<String, Handler>) -> anyhow::Result<()> {
    let kinds = handlers.keys().cloned().collect::<Vec<_>>();
    let worker = std::process::id().to_string();
    loop {
        if let Some(job) = bigit_db::claim(pool, &worker, &kinds).await? {
            let success = tokio::time::timeout(
                Duration::from_secs(55),
                handlers[&job.kind](JobContext {
                    _job: &job,
                    _pool: pool,
                }),
            )
            .await
            .unwrap_or(false);
            if !bigit_db::finish(pool, &job, success).await? {
                tracing::warn!(id = job.id, "lost job lease");
            }
        } else {
            tokio::select! {
                _=tokio::signal::ctrl_c()=>return Ok(()),
                _=tokio::time::sleep(Duration::from_secs(2))=>{}
            }
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    bigit_core::init_logging();
    let config = Config::load()?;
    let pool = bigit_db::connect(&config.database_url)
        .await
        .map_err(|_| anyhow::anyhow!("database connection failed"))?;
    run(&pool, HashMap::new())
        .await
        .map_err(|_| anyhow::anyhow!("queue unavailable"))
}

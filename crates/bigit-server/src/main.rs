#![forbid(unsafe_code)]
mod routes;
use anyhow::{Context, Result};
use bigit_core::config::Config;
use utoipa::OpenApi;

#[tokio::main]
async fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("openapi") {
        println!("{}", routes::Api::openapi().to_pretty_json()?);
        return Ok(());
    }
    bigit_core::init_logging();
    let config = Config::load()?;
    let owner = config
        .owner_url
        .as_ref()
        .context("migration credentials required")?;
    bigit_db::migrate(owner)
        .await
        .map_err(|_| anyhow::anyhow!("migration failed"))?;
    let pool = bigit_db::connect(&config.database_url)
        .await
        .map_err(|_| anyhow::anyhow!("database unavailable"))?;
    let listener = tokio::net::TcpListener::bind(config.listen).await?;
    drop(config);
    tracing::info!("listening");
    axum::serve(listener, routes::app().layer(axum::Extension(pool))).await?;
    Ok(())
}

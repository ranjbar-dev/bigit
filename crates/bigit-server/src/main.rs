#![forbid(unsafe_code)]
mod routes;
use anyhow::{Context, Result};
use bigit_core::config::Config;
use utoipa::OpenApi;

#[tokio::main]
async fn main() -> Result<()> {
    let command = std::env::args().nth(1);
    if command.as_deref() == Some("openapi") {
        let mut schema = routes::Api::openapi();
        schema.merge(bigit_server::contract::IdentityApi::openapi());
        println!("{}", schema.to_pretty_json()?);
        return Ok(());
    }
    bigit_core::init_logging();
    if command.as_deref() == Some("migrate") {
        return bigit_db::migrate(&Config::migration_url()?)
            .await
            .map_err(|_| anyhow::anyhow!("migration failed"));
    }
    let config = Config::load()?;
    match command.as_deref() {
        Some("serve") => anyhow::ensure!(
            config.owner_url.is_none(),
            "serve must not receive migration credentials"
        ),
        None => {
            let owner = config
                .owner_url
                .as_ref()
                .context("migration credentials required")?;
            bigit_db::migrate(owner)
                .await
                .map_err(|_| anyhow::anyhow!("migration failed"))?;
        }
        _ => anyhow::bail!("invalid command"),
    }
    let pool = bigit_db::connect(&config.database_url)
        .await
        .map_err(|_| anyhow::anyhow!("database unavailable"))?;
    let listener = tokio::net::TcpListener::bind(config.listen).await?;
    drop(config);
    tracing::info!("listening");
    axum::serve(listener, routes::app().layer(axum::Extension(pool))).await?;
    Ok(())
}

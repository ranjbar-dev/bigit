#![forbid(unsafe_code)]
mod admin;
#[cfg(test)]
mod authorization_tests;
mod browse;
mod identity;
mod issues;
mod markdown;
mod mentions;
mod merge_requests;
mod namespaces;
mod refs;
mod repo_tokens;
mod routes;
mod signatures;
mod ssh_keys;
mod tokens;
mod transport;
mod uploads;
use anyhow::{Context, Result};
use bigit_core::config::Config;
use utoipa::OpenApi;

#[tokio::main]
async fn main() -> Result<()> {
    let command = std::env::args().nth(1);
    if command.as_deref() == Some("openapi") {
        let mut schema = routes::Api::openapi();
        schema.merge(bigit_server::contract::IdentityApi::openapi());
        schema.merge(bigit_server::repository::RepositoryApi::openapi());
        schema.merge(bigit_server::planning::PlanningApi::openapi());
        schema.merge(bigit_server::code_review::MergeRequestApi::openapi());
        println!("{}", schema.to_pretty_json()?);
        return Ok(());
    }
    bigit_core::init_logging();
    if command.as_deref() == Some("migrate") {
        let url = tokio::task::spawn_blocking(Config::migration_url).await??;
        return bigit_db::migrate(&url)
            .await
            .map_err(|_| anyhow::anyhow!("migration failed"));
    }
    let config = tokio::task::spawn_blocking(Config::load).await??;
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
    let proxy = std::env::var("BIGIT__TRUSTED_PROXY_IP")
        .ok()
        .map(|v| v.parse())
        .transpose()
        .context("invalid trusted proxy address")?;
    let host_key = transport::start(pool.clone()).await?;
    tracing::info!("listening");
    axum::serve(
        listener,
        routes::app()
            .layer(axum::Extension(host_key))
            .layer(axum::Extension(pool))
            .layer(axum::Extension(identity::TrustedProxy(proxy)))
            .into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}

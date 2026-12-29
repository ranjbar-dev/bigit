#![forbid(unsafe_code)]
mod admin;
mod ai;
#[cfg(test)]
mod authorization_tests;
mod boards;
mod browse;
mod ci;
mod commit_users;
mod events;
mod identity;
mod images;
mod imports;
mod issues;
mod markdown;
mod mcp;
mod mentions;
mod merge_requests;
mod metrics;
mod mirrors;
mod namespaces;
mod notify;
mod packages;
#[cfg(test)]
mod perf_tests;
mod preview;
mod refs;
mod registry;
mod releases;
mod repo_tokens;
mod repository_edit;
mod routes;
mod search;
mod signatures;
mod snippets;
mod ssh_keys;
mod telegram;
mod templates;
mod tokens;
mod transport;
mod uploads;
mod webhooks;
mod wiki;
use anyhow::{Context, Result};
use bigit_core::config::Config;
use utoipa::OpenApi;

#[tokio::main]
async fn main() -> Result<()> {
    let command = std::env::args().nth(1);
    if command.as_deref() == Some("openapi") {
        let mut schema = routes::Api::openapi();
        schema.merge(bigit_server::contract::IdentityApi::openapi());
        schema.merge(bigit_server::people_api::PeopleApi::openapi());
        schema.merge(bigit_server::repository::RepositoryApi::openapi());
        schema.merge(bigit_server::planning::PlanningApi::openapi());
        schema.merge(bigit_server::code_review::MergeRequestApi::openapi());
        schema.merge(bigit_server::notifications::NotificationApi::openapi());
        schema.merge(bigit_server::pipelines::CiApi::openapi());
        schema.merge(bigit_server::registry_api::RegistryApi::openapi());
        schema.merge(bigit_server::packages_api::PackagesApi::openapi());
        schema.merge(bigit_server::integrations::IntegrationsApi::openapi());
        schema.merge(bigit_server::board_api::BoardApi::openapi());
        schema.merge(bigit_server::content_api::ContentApi::openapi());
        schema.merge(bigit_server::wiki_api::WikiApi::openapi());
        schema.merge(bigit_server::snippet_api::SnippetApi::openapi());
        schema.merge(bigit_server::remotes::RemotesApi::openapi());
        schema.merge(bigit_server::ai_api::AiApi::openapi());
        schema.merge(bigit_server::telegram_api::TelegramApi::openapi());
        schema.merge(bigit_server::mcp_api::McpApi::openapi());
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
    // The realtime listener holds its own connection, outside the request pool.
    let events_pool = bigit_db::events::listener_pool(&config.database_url)
        .map_err(|_| anyhow::anyhow!("database unavailable"))?;
    let listener = tokio::net::TcpListener::bind(config.listen).await?;
    drop(config);
    let proxy = std::env::var("BIGIT__TRUSTED_PROXY_IP")
        .ok()
        .map(|v| v.parse())
        .transpose()
        .context("invalid trusted proxy address")?;
    metrics::serve(pool.clone()).await?;
    let host_key = transport::start(pool.clone()).await?;
    let hub = events::Hub::new(pool.clone(), events::Limits::default());
    hub.start(events_pool);
    ci::tasks::spawn(pool.clone());
    packages::tasks::spawn(pool.clone());
    // Mirrors and imports touch repositories, which live on this server's volume.
    mirrors::spawn(pool.clone());
    imports::spawn(pool.clone());
    // The container registry: its own listener (registry host) and background tasks.
    let registry = registry::load()?;
    if let Some((state, address)) = &registry {
        let oci = tokio::net::TcpListener::bind(address).await?;
        let router = registry::oci::router(state.clone(), pool.clone())
            .layer(axum::Extension(identity::TrustedProxy(proxy)))
            .into_make_service_with_connect_info::<std::net::SocketAddr>();
        tokio::spawn(async move {
            if let Err(e) = axum::serve(oci, router)
                .with_graceful_shutdown(shutdown())
                .await
            {
                tracing::error!(error = %e, "registry listener failed");
            }
        });
        registry::tasks::spawn(pool.clone(), state.clone());
    }
    // The previews of the projects' sites: a listener of their own, like the registry.
    preview::serve(pool.clone(), shutdown()).await?;
    let search_index = search::open(&pool).await?;
    search::spawn(pool.clone(), search_index.clone());
    tracing::info!("listening");
    let closing = hub.clone();
    let app = match registry {
        Some((state, _)) => routes::app().layer(axum::Extension(state)),
        None => routes::app(),
    };
    axum::serve(
        listener,
        app.layer(axum::Extension(hub))
            .layer(axum::Extension(search_index))
            .layer(axum::Extension(host_key))
            .layer(axum::Extension(pool))
            .layer(axum::Extension(identity::TrustedProxy(proxy)))
            .into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown().await;
        // Long-lived event streams end now so in-flight requests can drain.
        closing.close();
    })
    .await?;
    Ok(())
}

/// SIGTERM (container stop) or Ctrl-C. Never resolves if signals cannot be installed.
async fn shutdown() {
    let interrupt = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let terminate = async {
            match signal(SignalKind::terminate()) {
                Ok(mut term) => {
                    term.recv().await;
                }
                Err(_) => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            _ = terminate => {}
            _ = interrupt => {}
        }
    }
    #[cfg(not(unix))]
    interrupt.await;
}

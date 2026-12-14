#![forbid(unsafe_code)]
mod init;
mod runner_token;
use anyhow::{Context, Result, ensure};
use bigit_core::config::Config;
use secrecy::ExposeSecret;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args = match args.as_slice() {
        [subcommand, args @ ..] if subcommand == "admin" => args,
        args => args,
    };
    if matches!(args, [command] if command == "init") {
        return tokio::task::spawn_blocking(init::initialize).await?;
    }
    if let [command, rest @ ..] = args
        && command == "runner-registration-token"
    {
        let output = runner_token::parse(rest)?;
        let config = tokio::task::spawn_blocking(Config::load).await??;
        let pool = bigit_db::connect(&config.database_url)
            .await
            .ok()
            .context("database connection failed")?;
        return runner_token::run(&pool, output).await;
    }
    if let [command, rest @ ..] = args
        && command == "search-reindex"
    {
        let project = match rest {
            [] => None,
            [flag, id] if flag == "--project" => Some(
                id.parse::<i64>()
                    .ok()
                    .filter(|i| *i > 0)
                    .context("invalid project id")?,
            ),
            _ => anyhow::bail!("usage: bigit-admin search-reindex [--project ID]"),
        };
        let config = tokio::task::spawn_blocking(Config::load).await??;
        let pool = bigit_db::connect(&config.database_url)
            .await
            .ok()
            .context("database connection failed")?;
        return search_reindex(&pool, project).await;
    }
    let [command, username_flag, username, email_flag, email] = args else {
        anyhow::bail!(
            "usage: bigit-admin init | create-admin --username USER --email EMAIL | runner-registration-token [--output FILE] | search-reindex [--project ID]"
        );
    };
    ensure!(
        command == "create-admin" && username_flag == "--username" && email_flag == "--email",
        "invalid command or options"
    );
    ensure!(
        bigit_mail::valid_account(username, email, username),
        "invalid username or email"
    );
    let config = tokio::task::spawn_blocking(Config::load).await??;
    let pool = bigit_db::connect(&config.database_url)
        .await
        .ok()
        .context("database connection failed")?;
    let token = bigit_crypto::token()?;
    let hash = bigit_crypto::digest(token.expose_secret());
    bigit_db::identity::invite(&pool, None, username, email, username, &hash, None)
        .await
        .ok()
        .context("could not create pending admin account")?;
    println!("{}", bigit_mail::invite_url(&token).expose_secret());
    Ok(())
}

/// Queues a rebuild of the search indexes (all, or one project); the server's indexer
/// does the work.
async fn search_reindex(pool: &bigit_db::PgPool, project: Option<i64>) -> Result<()> {
    let queued = bigit_db::search::request_reindex(pool, project)
        .await
        .ok()
        .context("could not queue the reindex")?;
    ensure!(queued, "no such project");
    println!("search reindex queued");
    Ok(())
}

#[cfg(test)]
mod search_tests {
    use super::*;

    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn reindex_is_queued(pool: bigit_db::PgPool) {
        sqlx::query!("DELETE FROM search_queue")
            .execute(&pool)
            .await
            .unwrap();
        search_reindex(&pool, None).await.unwrap();
        let all = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM search_queue WHERE kind='all' AND target_id=0"#
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(all, 1);
        assert!(search_reindex(&pool, Some(987_654)).await.is_err());
        let audited = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM audit_events WHERE action='admin.search_reindex'"#
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(audited, 2);
    }
}

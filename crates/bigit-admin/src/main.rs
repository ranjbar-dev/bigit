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
    let [command, username_flag, username, email_flag, email] = args else {
        anyhow::bail!(
            "usage: bigit-admin init | create-admin --username USER --email EMAIL | runner-registration-token [--output FILE]"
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

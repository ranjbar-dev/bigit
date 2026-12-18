#![forbid(unsafe_code)]
mod audit;
mod backup;
mod init;
mod rotate;
mod runner_token;
use anyhow::{Context, Result, ensure};
use bigit_core::config::Config;
use secrecy::ExposeSecret;

const USAGE: &str = "usage: bigit-admin init | init-monitoring [--dir DIR] \
| create-admin --username USER --email EMAIL | runner-registration-token [--output FILE] \
| search-reindex [--project ID] | generate-key --output FILE \
| rotate-key --old FILE --new FILE [--check] | backup-keygen --identity FILE --recipient FILE \
| telegram-bot < TOKEN_FILE | backup-encrypt --recipient AGE_RECIPIENT | backup-decrypt | audit-verify \
| audit-export --before YYYY-MM-DD | audit-prune --before YYYY-MM-DD";

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args = match args.as_slice() {
        [subcommand, args @ ..] if subcommand == "admin" => args,
        args => args,
    };
    let Some((command, rest)) = args.split_first() else {
        anyhow::bail!(USAGE);
    };
    match command.as_str() {
        "init" if rest.is_empty() => tokio::task::spawn_blocking(init::initialize).await?,
        "init-monitoring" => {
            let rest = rest.to_vec();
            tokio::task::spawn_blocking(move || init::monitoring(&rest)).await?
        }
        "runner-registration-token" => {
            let output = runner_token::parse(rest)?;
            runner_token::run(&pool().await?, output).await
        }
        "search-reindex" => {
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
            search_reindex(&pool().await?, project).await
        }
        "generate-key" => {
            let [flag, path] = rest else {
                anyhow::bail!("usage: bigit-admin generate-key --output FILE");
            };
            ensure!(
                flag == "--output",
                "usage: bigit-admin generate-key --output FILE"
            );
            let path = std::path::PathBuf::from(path);
            tokio::task::spawn_blocking(move || bigit_crypto::MasterKey::create_file(&path))
                .await?
                .ok()
                .context("cannot create the key file (it must not exist)")?;
            println!("new master key written");
            Ok(())
        }
        "rotate-key" => {
            let options = rotate::parse(rest)?;
            let check = options.check;
            let (old, new) =
                tokio::task::spawn_blocking(move || rotate::load_keys(&options)).await??;
            let report = rotate::run(&pool().await?, &old, &new, check).await?;
            report.print(check);
            if report.unreadable() > 0 {
                eprintln!("some values open with neither key; see above");
                std::process::exit(rotate::EXIT_UNREADABLE);
            }
            if check && report.sealed_rotated() > 0 {
                std::process::exit(rotate::EXIT_REMAINING);
            }
            Ok(())
        }
        "backup-keygen" => {
            let rest = rest.to_vec();
            tokio::task::spawn_blocking(move || backup::keygen(&rest)).await?
        }
        "backup-encrypt" => {
            let recipients = backup::parse_recipients(rest)?;
            tokio::task::spawn_blocking(move || {
                backup::encrypt(
                    &recipients,
                    std::io::stdin().lock(),
                    std::io::BufWriter::with_capacity(1 << 20, std::io::stdout().lock()),
                )
            })
            .await?
        }
        "backup-decrypt" if rest.is_empty() => {
            tokio::task::spawn_blocking(|| {
                backup::decrypt(
                    std::io::BufReader::with_capacity(1 << 20, std::io::stdin().lock()),
                    std::io::BufWriter::with_capacity(1 << 20, std::io::stdout().lock()),
                )
            })
            .await?
        }
        "create-admin" => create_admin(rest).await,
        "telegram-bot" if rest.is_empty() => telegram_bot().await,
        "audit-verify" if rest.is_empty() => {
            if !audit::verify(&pool().await?).await? {
                std::process::exit(audit::EXIT_BROKEN);
            }
            Ok(())
        }
        "audit-export" => {
            let before = audit::parse_before(rest, "bigit-admin audit-export --before YYYY-MM-DD")?;
            let n = audit::export(
                &pool().await?,
                before,
                std::io::BufWriter::with_capacity(1 << 20, std::io::stdout().lock()),
            )
            .await?;
            eprintln!("exported {n} audit events");
            Ok(())
        }
        "audit-prune" => {
            let before = audit::parse_before(rest, "bigit-admin audit-prune --before YYYY-MM-DD")?;
            let url = tokio::task::spawn_blocking(Config::migration_url)
                .await?
                .ok()
                .context("audit-prune needs the owner role (BIGIT__OWNER_URL_FILE)")?;
            let owner = bigit_db::connect(&url)
                .await
                .ok()
                .context("database connection failed")?;
            audit::prune(&owner, before).await
        }
        _ => anyhow::bail!(USAGE),
    }
}

async fn pool() -> Result<bigit_db::PgPool> {
    let config = tokio::task::spawn_blocking(Config::load).await??;
    bigit_db::connect(&config.database_url)
        .await
        .ok()
        .context("database connection failed")
}

/// Sets the Telegram notification bot. The token is read from standard input, never from
/// the command line; it is checked with Telegram and stored sealed.
async fn telegram_bot() -> Result<()> {
    let mut token = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin().lock(), &mut token)?;
    let token = secrecy::SecretString::from(token.trim().to_owned());
    let bot = bigit_core::telegram::Bot::new()?.identify(&token).await?;
    let sealed = bigit_crypto::MasterKey::load().await?.seal_column(
        "telegram_bot",
        "token_enc",
        1,
        token.expose_secret().as_bytes(),
    )?;
    bigit_db::telegram::set_bot(&pool().await?, None, &sealed, bot.id, &bot.username)
        .await
        .ok()
        .context("could not store the bot")?;
    println!("Telegram bot @{} is set", bot.username);
    Ok(())
}

async fn create_admin(args: &[String]) -> Result<()> {
    let [username_flag, username, email_flag, email] = args else {
        anyhow::bail!(USAGE);
    };
    ensure!(
        username_flag == "--username" && email_flag == "--email",
        "invalid command or options"
    );
    ensure!(
        bigit_mail::valid_account(username, email, username),
        "invalid username or email"
    );
    let pool = pool().await?;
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

//! `bigit-admin runner-registration-token [--output FILE]`: mints the instance runner
//! registration token on the server host (DEPLOYMENT.md §7), the CLI counterpart of
//! `POST /api/v1/runners/reset_registration_token`. The previous instance token is revoked.
//! The token is stored only as a SHA-256 hash; it is shown once on stdout or written to
//! `FILE` (mode 0600, replaced atomically) so it never reaches a terminal or a log.
use anyhow::{Context, Result, bail};
use bigit_db::PgPool;
use secrecy::{ExposeSecret, SecretString};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

/// Registration tokens expire after this many days (the API uses the same lifetime).
pub const TTL_DAYS: i32 = 30;

const USAGE: &str = "usage: bigit-admin runner-registration-token [--output FILE]";

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Stdout,
    File(PathBuf),
}

pub fn parse(args: &[String]) -> Result<Output> {
    match args {
        [] => Ok(Output::Stdout),
        [flag, path] if flag == "--output" && !path.is_empty() && !path.starts_with('-') => {
            Ok(Output::File(PathBuf::from(path)))
        }
        _ => bail!(USAGE),
    }
}

/// Rotates the instance registration token; returns it with its expiry time.
pub async fn issue(pool: &PgPool) -> Result<(SecretString, String)> {
    let token = bigit_crypto::prefixed_token("bgrt_")?;
    let raw = token.expose_secret();
    let expires_at = bigit_db::ci::runners::rotate_registration(
        pool,
        "instance",
        None,
        &bigit_crypto::digest(raw),
        &raw[..8],
        None,
        TTL_DAYS,
    )
    .await
    .ok()
    .context("could not store the registration token")?;
    Ok((token, expires_at))
}

/// Writes `token` to `path` readable by its owner only, replacing it atomically.
pub fn write_private(path: &Path, token: &SecretString) -> Result<()> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("the output path must name a file")?;
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let written = (|| {
        let mut file = options
            .open(&tmp)
            .context("cannot create the output file")?;
        file.write_all(format!("{}\n", token.expose_secret()).as_bytes())?;
        file.sync_all()?;
        fs::rename(&tmp, path).context("cannot replace the output file")
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

pub async fn run(pool: &PgPool, output: Output) -> Result<()> {
    let (token, expires_at) = issue(pool).await?;
    match output {
        Output::Stdout => println!("{}", token.expose_secret()),
        Output::File(path) => {
            write_private(&path, &token)?;
            println!(
                "Instance runner registration token written to {} (expires {expires_at}).",
                path.display()
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parses_arguments() {
        assert_eq!(parse(&[]).unwrap(), Output::Stdout);
        assert_eq!(
            parse(&args(&["--output", "/run/token"])).unwrap(),
            Output::File("/run/token".into())
        );
        for bad in [
            &["--output"][..],
            &["--output", ""],
            &["--output", "--force"],
            &["--token", "x"],
            &["--output", "a", "b"],
        ] {
            assert!(parse(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn writes_a_private_file_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("registration-token");
        write_private(&path, &SecretString::from("bgrt_first")).unwrap();
        write_private(&path, &SecretString::from("bgrt_second")).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "bgrt_second\n");
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            1,
            "no temp files left"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(write_private(&dir.path().join("missing/token"), &"x".to_owned().into()).is_err());
    }

    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn rotates_the_instance_token_without_an_actor(pool: PgPool) {
        let (first, _) = issue(&pool).await.unwrap();
        let (second, expires_at) = issue(&pool).await.unwrap();
        let (first, second) = (first.expose_secret(), second.expose_secret());
        assert_ne!(first, second);
        assert!(second.starts_with("bgrt_") && second.len() == 56);
        assert!(expires_at.ends_with('Z'));
        // Only the hash is stored; the registration endpoint's lookup finds the new token only.
        let live = |t: &str| {
            let pool = pool.clone();
            let hash = bigit_crypto::digest(t);
            async move {
                bigit_db::ci::runners::registration(&pool, &hash)
                    .await
                    .unwrap()
                    .map(|r| (r.scope_type, r.scope_id))
            }
        };
        assert_eq!(live(first).await, None);
        assert_eq!(live(second).await, Some(("instance".to_owned(), None)));
        let rows = sqlx::query!(
            r#"SELECT count(*) AS "rows!", count(*) FILTER (WHERE revoked_at IS NULL) AS "live!",
                count(*) FILTER (WHERE revoked_at IS NULL AND token_prefix = left($1, 8)) AS "current!",
                count(created_by) AS "creators!",
                bool_and(expires_at BETWEEN now() + interval '29 days' AND now() + interval '30 days') AS "ttl!"
             FROM ci_runner_registration_tokens WHERE scope_type = 'instance'"#,
            second
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            (rows.rows, rows.live, rows.current, rows.creators, rows.ttl),
            (2, 1, 1, 0, true)
        );
        let audits = sqlx::query!(
            r#"SELECT count(*) AS "events!", count(actor_id) AS "actors!" FROM audit_events
             WHERE action = 'runner_registration_token.rotate' AND entity_type = 'instance'"#
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((audits.events, audits.actors), (2, 0));
    }
}

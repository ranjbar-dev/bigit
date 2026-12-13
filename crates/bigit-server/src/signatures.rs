use bigit_db::{PgPool, signatures as db};
use bigit_git::signature::{self, Proof};
use bigit_server::repository::Signature;
use std::path::Path;

pub(crate) async fn verified(
    pool: &PgPool,
    project_id: i64,
    sha: &str,
    quarantine: Option<&Path>,
) -> bool {
    verify(pool, project_id, sha, quarantine)
        .await
        .is_ok_and(|s| s.status == "verified")
}
pub(crate) async fn verify(
    pool: &PgPool,
    project: i64,
    sha: &str,
    quarantine: Option<&Path>,
) -> anyhow::Result<Signature> {
    let owned = sha.to_owned();
    let path = quarantine.map(Path::to_path_buf);
    let proof = tokio::task::spawn_blocking(move || {
        let root = crate::refs::storage::root(project)
            .map_err(|_| std::io::Error::other("repository unavailable"))?;
        signature::inspect_at(&root, &owned, path.as_deref())
    })
    .await??;
    let mut key_id = None;
    let mut user_id = None;
    let status = match proof {
        Proof::Unsigned => "unverified",
        Proof::Invalid => "bad",
        Proof::Ssh { fingerprint, email } => {
            user_id = db::ssh_signer(pool, &fingerprint, &email).await?;
            key_id = Some(fingerprint);
            if user_id.is_some() {
                "verified"
            } else {
                "unknown_key"
            }
        }
        Proof::OpenPgp {
            email,
            signature,
            message,
        } => {
            let keys = db::pgp_signers(pool, &email).await?;
            let unknown = keys.is_empty();
            // rPGP parses untrusted data: a panic in the blocking task counts as a bad
            // signature instead of failing the request or the push.
            let signer = tokio::task::spawn_blocking(move || {
                keys.into_iter()
                    .find(|k| signature::verify_pgp(&k.public_key, &signature, &message).is_ok())
            })
            .await
            .ok()
            .flatten();
            if let Some(s) = signer {
                user_id = Some(s.user_id);
                key_id = Some(s.key_id);
                "verified"
            } else if unknown {
                "unknown_key"
            } else {
                "bad"
            }
        }
    };
    if quarantine.is_none() {
        db::record(pool, project, sha, status, key_id.as_deref(), user_id).await?;
    }
    Ok(Signature {
        status: status.into(),
        key_id,
        user_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refs::storage;
    use bigit_db::namespaces as ns;
    use std::{io::Write, process::Stdio};

    const KEY: &str = include_str!("../../bigit-git/tests/pgp/keys/ed.min.asc");
    const OTHER: &str = include_str!("../../bigit-git/tests/pgp/keys/other.asc");
    const SIGNED: &[u8] = include_bytes!("../../bigit-git/tests/pgp/commits/ed.raw");
    const TAMPERED: &[u8] = include_bytes!("../../bigit-git/tests/pgp/commits/ed-tampered.raw");

    fn store(root: &Path, raw: &[u8]) -> String {
        let mut child = bigit_git::repo::command(root)
            .args(["hash-object", "-t", "commit", "-w", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(raw).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    async fn cached(pool: &PgPool, project: i64, sha: &str) -> (String, Option<String>) {
        let row = sqlx::query!(
            "SELECT status,key_id FROM commit_signatures WHERE project_id=$1 AND sha=$2",
            project,
            sha
        )
        .fetch_one(pool)
        .await
        .unwrap();
        (row.status, row.key_id)
    }

    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn openpgp_commits_follow_the_current_keyring(pool: PgPool) {
        sqlx::query!("SELECT setval(pg_get_serial_sequence('projects','id'),99005,false)")
            .fetch_one(&pool)
            .await
            .unwrap();
        let user = sqlx::query!(
            "INSERT INTO users(username,email,name,state,email_verified_at)
             VALUES('fixture_ed','ed@example.test','Fixture ed','active',now()) RETURNING id"
        )
        .fetch_one(&pool)
        .await
        .unwrap()
        .id;
        let team = ns::create_group(&pool, user, None, "Team".into(), "team")
            .await
            .unwrap();
        let id = ns::create_project(&pool, user, team, "App".into(), "app", "private".into())
            .await
            .unwrap()
            .id;
        let dir = tempfile::tempdir().unwrap();
        let _guard = storage::test_storage(id, dir.path());
        let root = bigit_git::repo::initialize(dir.path(), id, None).unwrap();
        let sha = store(&root, SIGNED);
        let tampered = store(&root, TAMPERED);

        // No registered key for the committer address.
        let result = verify(&pool, id, &sha, None).await.unwrap();
        assert_eq!(
            (result.status.as_str(), result.user_id),
            ("unknown_key", None)
        );

        // A different certificate on the same address does not verify the commit.
        for (key_id, fingerprint, key) in [("B", "B".repeat(40), OTHER), ("A", "A".repeat(40), KEY)]
        {
            sqlx::query!(
                "INSERT INTO gpg_keys(user_id,key_id,fingerprint,public_key,emails)
                 VALUES($1,$2,$3,$4,ARRAY['ed@example.test'])",
                user,
                key_id.repeat(16),
                fingerprint,
                key
            )
            .execute(&pool)
            .await
            .unwrap();
            if key_id == "B" {
                let result = verify(&pool, id, &sha, None).await.unwrap();
                assert_eq!(result.status, "bad");
                assert_eq!(cached(&pool, id, &sha).await, ("bad".into(), None));
            }
        }

        let result = verify(&pool, id, &sha, None).await.unwrap();
        assert_eq!(result.status, "verified");
        assert_eq!(result.user_id, Some(user));
        assert_eq!(result.key_id.as_deref(), Some("AAAAAAAAAAAAAAAA"));
        assert_eq!(
            cached(&pool, id, &sha).await,
            ("verified".into(), Some("AAAAAAAAAAAAAAAA".into()))
        );
        assert!(verified(&pool, id, &sha, None).await);
        assert_eq!(
            verify(&pool, id, &tampered, None).await.unwrap().status,
            "bad"
        );

        // Removing the keys revalidates the cached result.
        sqlx::query!("DELETE FROM gpg_keys WHERE user_id=$1", user)
            .execute(&pool)
            .await
            .unwrap();
        let result = verify(&pool, id, &sha, None).await.unwrap();
        assert_eq!(
            (result.status.as_str(), result.user_id),
            ("unknown_key", None)
        );
        assert_eq!(cached(&pool, id, &sha).await, ("unknown_key".into(), None));
    }
}

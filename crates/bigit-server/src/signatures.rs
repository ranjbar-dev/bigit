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
            let signer = tokio::task::spawn_blocking(move || {
                keys.into_iter().find(|k| {
                    signature::verify_pgp(&k.public_key, &signature, &message).unwrap_or(false)
                })
            })
            .await?;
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

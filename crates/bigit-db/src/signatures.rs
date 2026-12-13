use sqlx::{PgPool, Result};
pub async fn ssh_signer(pool: &PgPool, fingerprint: &str, email: &str) -> Result<Option<i64>> {
    Ok(sqlx::query!(
        "SELECT u.id FROM ssh_keys k JOIN users u ON k.user_id=u.id WHERE k.fingerprint_sha256=$1
 AND u.state='active' AND u.email_verified_at IS NOT NULL AND u.email=$2::text::citext
 AND (k.expires_at IS NULL OR k.expires_at>now())",
        fingerprint,
        email
    )
    .fetch_optional(pool)
    .await?
    .map(|r| r.id))
}
pub struct Signer {
    pub user_id: i64,
    pub key_id: String,
    pub public_key: String,
}
pub async fn pgp_signers(pool: &PgPool, email: &str) -> Result<Vec<Signer>> {
    sqlx::query_as!(Signer,"SELECT k.user_id,k.key_id,k.public_key FROM gpg_keys k JOIN users u ON u.id=k.user_id
 WHERE u.state='active' AND u.email_verified_at IS NOT NULL AND u.email=$1::text::citext AND lower($1)=ANY(k.emails)
 ORDER BY k.id DESC LIMIT 32",email).fetch_all(pool).await
}
pub async fn record(
    pool: &PgPool,
    project: i64,
    sha: &str,
    status: &str,
    key: Option<&str>,
    user: Option<i64>,
) -> Result<()> {
    sqlx::query!("INSERT INTO commit_signatures AS s(project_id,sha,status,key_id,user_id) VALUES($1,$2,$3,$4,$5)
 ON CONFLICT(project_id,sha) DO UPDATE SET status=$3,key_id=$4,user_id=$5,updated_at=now()
 WHERE (s.status,s.key_id,s.user_id) IS DISTINCT FROM ($3,$4,$5)",project,sha,status,key,user).execute(pool).await?;
    Ok(())
}

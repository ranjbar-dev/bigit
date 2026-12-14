use sqlx::{PgPool, Result};
pub struct Token {
    pub id: i64,
    pub name: String,
    pub scopes: Vec<String>,
    pub token_prefix: String,
    pub expires_at: String,
    pub last_used_at: Option<String>,
}

pub async fn list(pool: &PgPool, user: i64, after: i64, limit: i64) -> Result<Vec<Token>> {
    sqlx::query_as!(Token,r#"SELECT id,name,scopes,token_prefix,
      to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') as "expires_at!",
      to_char(last_used_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') as "last_used_at?"
      FROM personal_access_tokens WHERE user_id=$1 AND revoked_at IS NULL AND id>$2 ORDER BY id LIMIT $3"#,user,after,limit)
    .fetch_all(pool).await
}

pub async fn issue(
    pool: &PgPool,
    user: i64,
    name: &str,
    scopes: &[String],
    expires: i64,
    prefix: &str,
    hash: &[u8],
) -> Result<Option<Token>> {
    let mut tx = pool.begin().await?;
    let Some(token)=sqlx::query_as!(Token,r#"INSERT INTO personal_access_tokens(user_id,name,scopes,expires_at,token_prefix,token_hash)
      SELECT $1,$2,$3,to_timestamp($4::bigint),$5,$6
      WHERE to_timestamp($4::bigint)>now() AND to_timestamp($4::bigint)<=now()+interval '365 days'
      RETURNING id,name,scopes,token_prefix,
      to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') as "expires_at!",
      NULL::text as "last_used_at?""#,user,name,scopes,expires,prefix,hash).fetch_optional(&mut *tx).await? else{return Ok(None)};
    sqlx::query!("INSERT INTO audit_events(actor_id,action,entity_type,entity_id) VALUES($1,'token.create','personal_access_token',$2)",user,token.id).execute(&mut *tx).await?;
    sqlx::query!(
        "INSERT INTO jobs(kind,payload) VALUES('send_email',$1)",
        serde_json::json!({"user_id":user,"event":"new_token"})
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!("INSERT INTO jobs(kind,payload,run_at) SELECT 'send_email',$2,expires_at-interval '7 days' FROM personal_access_tokens WHERE id=$1 AND expires_at>now()+interval '7 days'",token.id,serde_json::json!({"user_id":user,"token_id":token.id,"event":"token_expiry"})).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Some(token))
}
pub async fn active(pool: &PgPool, user: i64, id: i64) -> Result<bool> {
    Ok(sqlx::query!("SELECT id FROM personal_access_tokens WHERE user_id=$1 AND id=$2 AND revoked_at IS NULL AND expires_at>now()",user,id).fetch_optional(pool).await?.is_some())
}
pub async fn revoke(pool: &PgPool, user: i64, id: i64) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let result=sqlx::query!("UPDATE personal_access_tokens SET revoked_at=now(),updated_at=now() WHERE user_id=$1 AND id=$2 AND revoked_at IS NULL",user,id).execute(&mut *tx).await?;
    if result.rows_affected() != 1 {
        return Ok(false);
    }
    sqlx::query!("INSERT INTO audit_events(actor_id,action,entity_type,entity_id) VALUES($1,'token.revoke','personal_access_token',$2)",user,id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(true)
}

pub struct Principal {
    pub user_id: i64,
    pub scopes: Vec<String>,
}
pub async fn resolve(pool: &PgPool, hash: &[u8]) -> Result<Option<Principal>> {
    // `last_used_at` is written at most every ten minutes (as in GitLab), so a busy token
    // does not turn every request into a write on one row.
    sqlx::query_as!(Principal,r#"WITH t AS (
        SELECT t.id,t.user_id,t.scopes,t.last_used_at FROM personal_access_tokens t JOIN users u ON u.id=t.user_id
        WHERE t.token_hash=$1 AND t.revoked_at IS NULL AND t.expires_at>now()
        AND u.state='active' AND NOT u.is_bot AND NOT enrollment_due(u.id)
      ), used AS (
        UPDATE personal_access_tokens p SET last_used_at=now() FROM t
        WHERE p.id=t.id AND (t.last_used_at IS NULL OR t.last_used_at<now()-interval '10 minutes')
      )
      SELECT user_id AS "user_id!",scopes AS "scopes!" FROM t"#,hash).fetch_optional(pool).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[sqlx::test]
    async fn lifecycle(pool: PgPool) -> Result<()> {
        let id=sqlx::query!("INSERT INTO users(username,email,name,state) VALUES('alice','alice@example.test','Alice','active') RETURNING id").fetch_one(&pool).await?.id;
        let hash = sqlx::query!(
            r#"SELECT gen_random_bytes(32) as "hash!",extract(epoch FROM now())::bigint as "ts!""#
        )
        .fetch_one(&pool)
        .await?;
        let scopes = vec![String::from("read_api")];
        for date in [hash.ts - 1, hash.ts + 366 * 86400] {
            assert!(
                issue(&pool, id, "token", &scopes, date, "prefix00", &hash.hash)
                    .await?
                    .is_none()
            );
        }
        let token = issue(
            &pool,
            id,
            "token",
            &scopes,
            hash.ts + 86400,
            "prefix00",
            &hash.hash,
        )
        .await?
        .unwrap();
        assert_eq!(resolve(&pool, &hash.hash).await?.unwrap().scopes, scopes);
        assert!(!revoke(&pool, id + 1, token.id).await?);
        assert!(revoke(&pool, id, token.id).await?);
        assert!(resolve(&pool, &hash.hash).await?.is_none());
        assert!(list(&pool, id, 0, 20).await?.is_empty());
        Ok(())
    }
}

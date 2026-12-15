use super::*;

const ROUNDS: usize = 24;

/// A distinct 32-byte token or CSRF hash.
fn hash(kind: u8, n: usize) -> Vec<u8> {
    let mut out = vec![kind; 32];
    out[..8].copy_from_slice(&(n as u64).to_be_bytes());
    out
}

/// Sign-ins lock the user's row; any audited action of the same user holds the audit
/// chain's lock while its `actor_id` key check waits for that row. Unless every sign-in
/// takes the chain's lock before the row (`audit_chain::lock`), the two deadlock and
/// Postgres aborts one of them (a 500 for the user).
#[sqlx::test]
async fn sign_ins_and_audited_actions_of_one_user_do_not_deadlock(pool: PgPool) -> Result<()> {
    let id = sqlx::query_scalar!(
        "INSERT INTO users(username,email,name,state,password_hash,email_verified_at)
         VALUES('signer','signer@example.test','Signer','active','hash',now()) RETURNING id"
    )
    .fetch_one(&pool)
    .await?;
    // Sessions for the concurrent revocations (each one audited as the user).
    let mut sessions = Vec::new();
    for n in 0..ROUNDS {
        let token = hash(1, n);
        sessions.push(
            sqlx::query_scalar!(
                "INSERT INTO sessions(user_id,token_hash,csrf_hash,ip,mfa_verified,expires_at)
                 VALUES($1,$2,$2,'127.0.0.1',true,now()+interval '1 day') RETURNING id",
                id,
                &token
            )
            .fetch_one(&pool)
            .await?,
        );
    }
    let mut tasks = tokio::task::JoinSet::new();
    for (n, session) in sessions.into_iter().enumerate() {
        let p = pool.clone();
        tasks.spawn(async move {
            let credentials = credentials(&p, "signer").await?.expect("the user exists");
            let token = hash(2, n);
            let csrf = hash(3, n);
            let new = NewSession {
                previous: None,
                token_hash: &token,
                csrf_hash: &csrf,
                ip: "127.0.0.1",
                user_agent: None,
            };
            login(&p, &credentials, None, &new, false).await
        });
        let p = pool.clone();
        tasks.spawn(async move { revoke(&p, id, session).await.map(|_| ()) });
    }
    while let Some(done) = tasks.join_next().await {
        done.expect("the task ran")?;
    }
    let logins = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM audit_events WHERE action='auth.login' AND actor_id=$1"#,
        id
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(logins, ROUNDS as i64);
    Ok(())
}

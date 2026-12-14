use super::*;

/// Enables TOTP and returns the recovery codes and the rotated session, put back in sudo
/// mode (enabling TOTP issues a new session).
async fn enable_totp(pool: &PgPool, session: &TestSession) -> (Value, TestSession) {
    let _ = master_key();
    let setup =
        json_body(send(pool, "POST", "/user/totp/setup", Some(session), json!({})).await).await;
    let otp = totp_rs::TOTP::from_url(setup["otpauth_uri"].as_str().unwrap()).unwrap();
    let code = otp.generate_current().unwrap();
    let enabled = send(
        pool,
        "POST",
        "/user/totp/enable",
        Some(session),
        json!({"code":code}),
    )
    .await;
    let rotated = cookies(&enabled, session.user_id);
    sqlx::query!(
        "UPDATE sessions SET sudo_until=now()+interval '15 minutes' WHERE user_id=$1 AND revoked_at IS NULL",
        session.user_id
    )
    .execute(pool)
    .await
    .unwrap();
    (json_body(enabled).await, rotated)
}

async fn count(pool: &PgPool, sql_action: &str, user: i64) -> i64 {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM audit_events WHERE action=$1 AND entity_id=$2"#,
        sql_action,
        user
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn totp_disable_and_recovery_codes(pool: PgPool) {
    let user = signed_in(&pool, false, true).await;
    let unelevated = signed_in(&pool, false, false).await;
    for path in ["/user/totp", "/user/totp/recovery_codes"] {
        let method = if path == "/user/totp" {
            "DELETE"
        } else {
            "POST"
        };
        assert_eq!(
            send(&pool, method, path, None, json!({})).await.status(),
            401
        );
        assert_eq!(
            send(&pool, method, path, Some(&unelevated), json!({}))
                .await
                .status(),
            403
        );
        // Nothing to disable or regenerate without TOTP.
        assert_eq!(
            send(&pool, method, path, Some(&user), json!({}))
                .await
                .status(),
            404
        );
    }
    let (first, user) = enable_totp(&pool, &user).await;
    let old: Vec<Vec<u8>> = sqlx::query_scalar!(
        "SELECT code_hash FROM recovery_codes WHERE user_id=$1",
        user.user_id
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(old.len(), 10);
    let regenerated = json_body(
        send(
            &pool,
            "POST",
            "/user/totp/recovery_codes",
            Some(&user),
            json!({}),
        )
        .await,
    )
    .await;
    let codes = regenerated["recovery_codes"].as_array().unwrap();
    assert_eq!(codes.len(), 10);
    assert_ne!(codes[0], first["recovery_codes"][0]);
    let new: Vec<Vec<u8>> = sqlx::query_scalar!(
        "SELECT code_hash FROM recovery_codes WHERE user_id=$1",
        user.user_id
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(new.len(), 10);
    assert!(new.iter().all(|h| !old.contains(h)));
    assert_eq!(count(&pool, "totp.recovery_codes", user.user_id).await, 1);

    // Under instance enforcement the only second factor stays, even during the grace period.
    sqlx::query!(
        "INSERT INTO instance_settings(key,value) VALUES('security',
         jsonb_build_object('require_2fa',true,'grace_days',30,'started_at',now()))"
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        send(&pool, "DELETE", "/user/totp", Some(&user), json!({}))
            .await
            .status(),
        409
    );
    // A passkey is another factor: TOTP can go, but then the passkey is the last one.
    let passkey = sqlx::query_scalar!(
        "INSERT INTO webauthn_credentials(user_id,name,credential_id,passkey)
         VALUES($1,'key','\\x01'::bytea,'{}') RETURNING id",
        user.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    // Another session of the same user is revoked by the change.
    let other = crypto::token().unwrap();
    sqlx::query!(
        "INSERT INTO sessions(user_id,token_hash,csrf_hash,mfa_verified,expires_at)
         VALUES($1,$2,$2,true,now()+interval '1 day')",
        user.user_id,
        &digest(other.expose_secret())[..]
    )
    .execute(&pool)
    .await
    .unwrap();
    let disabled = send(&pool, "DELETE", "/user/totp", Some(&user), json!({})).await;
    assert_eq!(disabled.status(), 204);
    let rotated = cookies(&disabled, user.user_id);
    assert_eq!(
        send(&pool, "GET", "/user", Some(&user), json!({}))
            .await
            .status(),
        401
    );
    let state = sqlx::query!(
        r#"SELECT totp_secret_enc IS NULL AS "secret!",totp_enabled_at IS NULL AS "off!",
        (SELECT count(*) FROM recovery_codes r WHERE r.user_id=u.id) AS "codes!",
        (SELECT count(*) FROM sessions s WHERE s.user_id=u.id AND s.revoked_at IS NULL) AS "live!",
        (SELECT count(*) FROM jobs j WHERE j.kind='send_email' AND j.payload->>'event'='totp_disabled'
           AND (j.payload->>'user_id')::bigint=u.id) AS "mail!"
        FROM users u WHERE u.id=$1"#,
        user.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(state.secret && state.off);
    assert_eq!((state.codes, state.live, state.mail), (0, 1, 1));
    assert_eq!(count(&pool, "totp.disabled", user.user_id).await, 1);
    // The last passkey under enforcement cannot be removed.
    let path = format!("/user/webauthn/{passkey}");
    assert_eq!(
        send(&pool, "DELETE", &path, Some(&rotated), json!({}))
            .await
            .status(),
        409
    );
    assert_eq!(
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM webauthn_credentials WHERE id=$1"#,
            passkey
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
    );
    // Without enforcement it can.
    sqlx::query!("DELETE FROM instance_settings WHERE key='security'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        send(&pool, "DELETE", &path, Some(&rotated), json!({}))
            .await
            .status(),
        204
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn group_enforcement_keeps_the_last_factor(pool: PgPool) {
    let user = signed_in(&pool, false, true).await;
    let (_, user) = enable_totp(&pool, &user).await;
    let created = crate::authorization_tests::request(
        &pool,
        "POST",
        "/groups",
        Some(&user),
        None,
        json!({"name":"Sec","path":"sec"}),
    )
    .await;
    let group = json_body(created).await["id"].as_i64().unwrap();
    sqlx::query!(
        "UPDATE groups SET require_2fa=true,enforcement_started_at=now() WHERE id=$1",
        group
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        send(&pool, "DELETE", "/user/totp", Some(&user), json!({}))
            .await
            .status(),
        409
    );
}

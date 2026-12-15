//! Re-authentication (sudo mode): every refusal carries a reason, the password is taken
//! exactly as at sign-in, and administrators with two-factor authentication can invite.
use super::*;
use crate::authorization_tests::request;

/// Status, problem `code` and `Retry-After` of a full-app response (with the envelope).
async fn problem(response: Response) -> (u16, Option<String>, Option<String>) {
    let status = response.status().as_u16();
    let retry = response
        .headers()
        .get(header::RETRY_AFTER)
        .map(|v| v.to_str().unwrap().to_owned());
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
    assert_eq!(body["status"], status, "{body}");
    (status, body["code"].as_str().map(str::to_owned), retry)
}

/// An active account with `password`, signed in through invitation acceptance.
async fn account(pool: &PgPool, name: &str, password: &str, admin: bool) -> TestSession {
    let invite = crypto::token().unwrap();
    let row = db::invite(
        pool,
        None,
        name,
        &format!("{name}@example.test"),
        name,
        &digest(invite.expose_secret()),
        None,
    )
    .await
    .unwrap();
    let accepted = request(
        pool,
        "POST",
        &format!("/auth/invitations/{}/accept", invite.expose_secret()),
        None,
        None,
        json!({ "password": password }),
    )
    .await;
    assert_eq!(accepted.status(), 200);
    sqlx::query!("UPDATE users SET is_admin=$2 WHERE id=$1", row.id, admin)
        .execute(pool)
        .await
        .unwrap();
    cookies(&accepted, row.id)
}

async fn sudo(pool: &PgPool, session: &TestSession, password: &str) -> Response {
    request(
        pool,
        "POST",
        "/auth/sudo",
        Some(session),
        None,
        json!({ "password": password }),
    )
    .await
}

async fn invite(pool: &PgPool, session: &TestSession, name: &str) -> Response {
    request(
        pool,
        "POST",
        "/admin/users",
        Some(session),
        None,
        json!({"username": name, "email": format!("{name}@example.test"), "name": name}),
    )
    .await
}

async fn failures(pool: &PgPool, id: i64) -> i32 {
    sqlx::query_scalar!("SELECT failed_attempts FROM users WHERE id=$1", id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Ends the sudo window a verified sign-in or re-authentication opened.
async fn end_sudo(pool: &PgPool, user: i64) {
    sqlx::query!(
        "UPDATE sessions SET sudo_until=now()-interval '1 second' WHERE user_id=$1",
        user
    )
    .execute(pool)
    .await
    .unwrap();
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn sudo_refusals_carry_a_reason(pool: PgPool) {
    let _argon = argon_serial().await;
    master_key();
    let password = "correct horse battery 42";
    let session = account(&pool, "alice", password, false).await;
    let id = session.user_id;

    let wrong = problem(sudo(&pool, &session, "not the password!").await).await;
    assert_eq!(wrong, (401, Some("wrong_password".into()), None));
    assert_eq!(failures(&pool, id).await, 1);

    let granted = sudo(&pool, &session, password).await;
    assert_eq!(granted.status(), 204);
    let elevated = cookies(&granted, id);
    assert_eq!(
        failures(&pool, id).await,
        0,
        "success resets the failure count"
    );
    let me = request(&pool, "GET", "/user", Some(&elevated), None, json!({})).await;
    assert!(json_body(me).await["sudo_expires_at"].is_string());

    // The rotated-out session (a second tab's stale cookie, a double submit).
    let stale = problem(sudo(&pool, &session, password).await).await;
    assert_eq!(stale, (401, Some("session_expired".into()), None));
    // No session at all: anonymous, nothing to tell.
    let anonymous = request(
        &pool,
        "POST",
        "/auth/sudo",
        None,
        None,
        json!({"password": password}),
    )
    .await;
    assert_eq!(problem(anonymous).await, (401, None, None));

    let forged = TestSession {
        cookie: elevated.cookie.clone(),
        csrf: "A".repeat(43),
        user_id: id,
    };
    let csrf = problem(sudo(&pool, &forged, password).await).await;
    assert_eq!(csrf, (403, Some("csrf_failed".into()), None));

    // Soft lock: the correct password is refused with the time left, not as wrong.
    sqlx::query!(
        "UPDATE users SET locked_until=now()+interval '30 minutes' WHERE id=$1",
        id
    )
    .execute(&pool)
    .await
    .unwrap();
    let (status, code, retry) = problem(sudo(&pool, &elevated, password).await).await;
    assert_eq!((status, code.as_deref()), (429, Some("account_locked")));
    let seconds: u32 = retry.unwrap().parse().unwrap();
    assert!((1700..=1800).contains(&seconds), "{seconds}");
    assert_eq!(
        failures(&pool, id).await,
        0,
        "a locked attempt is not counted"
    );
    sqlx::query!("UPDATE users SET locked_until=NULL WHERE id=$1", id)
        .execute(&pool)
        .await
        .unwrap();

    // The sign-in bucket (10 per 15 minutes per address and account) answers 429.
    let mut limited = None;
    for _ in 0..12 {
        let refused = problem(sudo(&pool, &elevated, "still not the password").await).await;
        if refused.0 == 429 {
            limited = Some(refused);
            break;
        }
        assert_eq!(refused, (401, Some("wrong_password".into()), None));
    }
    let (status, code, retry) = limited.expect("rate limited");
    assert_eq!((status, code.as_deref()), (429, Some("rate_limited")));
    assert!(retry.unwrap().parse::<u32>().unwrap() > 0);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn administrator_with_totp_invites_after_password_sudo(pool: PgPool) {
    let _argon = argon_serial().await;
    master_key();
    let password = "admin password 2026!";
    let first = account(&pool, "root", password, true).await;
    let id = first.user_id;
    let elevated = cookies(&sudo(&pool, &first, password).await, id);
    let setup = request(
        &pool,
        "POST",
        "/user/totp/setup",
        Some(&elevated),
        None,
        json!({}),
    )
    .await;
    let setup = json_body(setup).await;
    let otp = totp_rs::TOTP::from_url(setup["otpauth_uri"].as_str().unwrap()).unwrap();
    let enabled = request(
        &pool,
        "POST",
        "/user/totp/enable",
        Some(&elevated),
        None,
        json!({"code": otp.generate_current().unwrap()}),
    )
    .await;
    assert_eq!(enabled.status(), 200);

    // A fresh sign-in: password, then the authenticator code.
    let login = json!({"login": "root", "password": password});
    let challenge = request(&pool, "POST", "/auth/login", None, None, login).await;
    let pending = cookies(&challenge, id);
    assert_eq!(json_body(challenge).await["mfa_required"], true);
    // Before the second factor, sudo and the invitation say so.
    let early = problem(sudo(&pool, &pending, password).await).await;
    assert_eq!(early, (401, Some("second_factor_required".into()), None));
    let early = problem(invite(&pool, &pending, "early").await).await;
    assert_eq!(early, (401, Some("second_factor_required".into()), None));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let verified = request(
        &pool,
        "POST",
        "/auth/mfa/totp",
        Some(&pending),
        None,
        json!({"code": otp.generate(now + 30)}),
    )
    .await;
    assert_eq!(verified.status(), 200);
    let admin = cookies(&verified, id);

    // Invitation authorization: anonymous and non-admins see nothing, an administrator
    // outside sudo mode is told why, inside it succeeds.
    let anonymous = request(
        &pool,
        "POST",
        "/admin/users",
        None,
        None,
        json!({"username":"x","email":"x@example.test","name":"x"}),
    )
    .await;
    assert_eq!(anonymous.status(), 404);
    let member = account(&pool, "member", "member password 2026", false).await;
    assert_eq!(invite(&pool, &member, "nope").await.status(), 404);
    end_sudo(&pool, id).await;
    let outside = problem(invite(&pool, &admin, "dev").await).await;
    assert_eq!(outside, (403, Some("sudo_required".into()), None));

    // Sudo needs the password only: the session already passed the second factor.
    let granted = sudo(&pool, &admin, password).await;
    assert_eq!(granted.status(), 204);
    let admin = cookies(&granted, id);
    let created = invite(&pool, &admin, "dev").await;
    assert_eq!(json_body(created).await["username"], "dev");
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn sudo_takes_the_password_exactly_as_sign_in_does(pool: PgPool) {
    let _argon = argon_serial().await;
    master_key();
    // Leading and trailing spaces and non-ASCII characters (NFC), as a manager fills them.
    let password = "  Grüße, Zoë — 密码 ok  ";
    let session = account(&pool, "unicode", password, false).await;
    let id = session.user_id;
    let decomposed = "  Gru\u{308}ße, Zoe\u{308} — 密码 ok  ";
    // Neither sign-in nor sudo trims or normalizes: both refuse the same variants.
    for candidate in [password.trim(), decomposed] {
        let login = json!({"login": "unicode", "password": candidate});
        let signed = request(&pool, "POST", "/auth/login", None, None, login).await;
        assert_eq!(signed.status(), 401, "sign-in {candidate:?}");
        let refused = problem(sudo(&pool, &session, candidate).await).await;
        assert_eq!(refused, (401, Some("wrong_password".into()), None));
    }
    let login = json!({"login": "unicode", "password": password});
    let signed = request(&pool, "POST", "/auth/login", None, None, login).await;
    assert_eq!(signed.status(), 200);
    let elevated = sudo(&pool, &session, password).await;
    assert_eq!(elevated.status(), 204);
    // Sudo rotated the session: the new cookies re-authenticate, the old ones are gone.
    let next = cookies(&elevated, id);
    assert_eq!(sudo(&pool, &next, password).await.status(), 204);
    let me = request(&pool, "GET", "/user", Some(&session), None, json!({})).await;
    assert_eq!(
        problem(me).await,
        (401, Some("session_expired".into()), None)
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn sudo_after_session_rotation(pool: PgPool) {
    let _argon = argon_serial().await;
    master_key();
    let password = "rotation password 77";
    let first = account(&pool, "rotor", password, true).await;
    let id = first.user_id;
    // A password change rotates the session (and keeps the old password from working).
    let changed = request(
        &pool,
        "PUT",
        "/user/password",
        Some(&first),
        None,
        json!({"current_password": password, "new_password": "the new password 88"}),
    )
    .await;
    assert_eq!(changed.status(), 204);
    let rotated = cookies(&changed, id);
    end_sudo(&pool, id).await;
    let stale = problem(sudo(&pool, &first, "the new password 88").await).await;
    assert_eq!(stale, (401, Some("session_expired".into()), None));
    let old = problem(sudo(&pool, &rotated, password).await).await;
    assert_eq!(old, (401, Some("wrong_password".into()), None));
    let granted = sudo(&pool, &rotated, "the new password 88").await;
    assert_eq!(granted.status(), 204);
    let elevated = cookies(&granted, id);
    // The pre-sudo cookie no longer works anywhere; the new one is in sudo mode.
    let me = request(&pool, "GET", "/user", Some(&rotated), None, json!({})).await;
    assert_eq!(
        problem(me).await,
        (401, Some("session_expired".into()), None)
    );
    assert_eq!(invite(&pool, &elevated, "after").await.status(), 200);
}

use super::*;
use axum::{
    Extension,
    body::{Body, to_bytes},
    http::Request,
};
use serde_json::{Value, json};
use tower::ServiceExt;
mod factors;
mod passkeys;
mod sudo;

pub(crate) struct TestSession {
    pub cookie: String,
    pub csrf: String,
    pub user_id: i64,
}

/// Argon2id work is capped process-wide: `bigit_crypto` answers excess callers
/// with `Busy` (429) instead of queueing. Tests that hash or verify passwords take
/// this lock so parallel test threads cannot exhaust the production cap.
pub(crate) async fn argon_serial() -> tokio::sync::MutexGuard<'static, ()> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    LOCK.lock().await
}

/// The process-wide master key, generated once for the test binary.
pub(crate) fn master_key() -> &'static MasterKey {
    let _ = KEY.set(MasterKey::generate().unwrap());
    KEY.get().unwrap()
}

pub(crate) async fn signed_in(pool: &PgPool, admin: bool, sudo: bool) -> TestSession {
    let username = format!("user_{}", uuid::Uuid::new_v4().simple());
    let email = format!("{username}@example.test");
    let user_id=sqlx::query!("INSERT INTO users(username,email,name,is_admin,state) VALUES ($1::text,$2::text,$1::text,$3,'active') RETURNING id",username,email,admin)
        .fetch_one(pool).await.unwrap().id;
    let session = crypto::token().unwrap();
    let csrf = crypto::token().unwrap();
    sqlx::query!("INSERT INTO sessions(user_id,token_hash,csrf_hash,mfa_verified,sudo_until,expires_at)
       VALUES ($1,$2,$3,true,CASE WHEN $4 THEN now()+interval '15 minutes' END,now()+interval '30 days')",
       user_id,&digest(session.expose_secret())[..],&digest(csrf.expose_secret())[..],sudo).execute(pool).await.unwrap();
    TestSession {
        user_id,
        cookie: format!(
            "{SESSION}={}; {CSRF}={}",
            session.expose_secret(),
            csrf.expose_secret()
        ),
        csrf: csrf.expose_secret().into(),
    }
}

async fn send(
    pool: &PgPool,
    method: &str,
    path: &str,
    session: Option<&TestSession>,
    body: Value,
) -> Response {
    let mut req = Request::builder()
        .method(method)
        .uri(format!("/api/v1{path}"))
        .header("origin", bigit_mail::origin())
        .header("content-type", "application/json");
    if let Some(s) = session {
        req = req
            .header("cookie", &s.cookie)
            .header("x-csrf-token", &s.csrf);
    }
    register(Router::new())
        .layer(Extension(pool.clone()))
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
}

async fn json_body(resp: Response) -> Value {
    assert_eq!(resp.status(), Status::OK);
    serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

pub(crate) fn cookies(resp: &Response, user_id: i64) -> TestSession {
    let mut fields = Vec::new();
    for cookie in resp.headers().get_all(header::SET_COOKIE) {
        let value = cookie.to_str().unwrap();
        assert!(value.contains("HttpOnly; Secure; SameSite=Lax"));
        fields.push(value.split(';').next().unwrap());
    }
    assert_eq!(fields.len(), 2);
    TestSession {
        user_id,
        cookie: fields.join("; "),
        csrf: fields[1].split_once('=').unwrap().1.to_string(),
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn policy_matrix(pool: PgPool) {
    let ordinary = signed_in(&pool, false, false).await;
    let other = signed_in(&pool, false, false).await;
    let admin = signed_in(&pool, true, false).await;
    let elevated = signed_in(&pool, true, true).await;
    let _ = KEY.set(MasterKey::generate().unwrap());
    for (method, path, status) in [
        ("GET", "/user", 401),
        ("GET", "/csrf", 401),
        ("GET", "/user/sessions", 401),
        ("DELETE", "/user/sessions/1", 401),
        ("POST", "/auth/logout", 401),
        ("POST", "/user/totp/setup", 401),
        ("POST", "/user/totp/enable", 401),
        ("POST", "/auth/mfa/totp", 401),
        ("POST", "/auth/mfa/recovery", 401),
        ("POST", "/auth/sudo", 401),
        ("POST", "/admin/users", 404),
    ] {
        assert_eq!(
            send(&pool, method, path, None, json!({}))
                .await
                .status()
                .as_u16(),
            status,
            "{path}"
        );
    }
    for path in ["/user", "/user/sessions", "/csrf"] {
        assert_eq!(
            send(&pool, "GET", path, Some(&ordinary), json!({}))
                .await
                .status(),
            200
        );
    }
    for path in [
        "/user/totp/setup",
        "/user/totp/enable",
        "/auth/mfa/totp",
        "/auth/mfa/recovery",
    ] {
        assert_eq!(
            send(&pool, "POST", path, Some(&ordinary), json!({}))
                .await
                .status(),
            403
        );
    }
    let invitation = json!({"username":"dev","email":"dev@example.test","name":"Developer"});
    for (actor, expected) in [(&ordinary, 404), (&admin, 403), (&elevated, 200)] {
        assert_eq!(
            send(
                &pool,
                "POST",
                "/admin/users",
                Some(actor),
                invitation.clone()
            )
            .await
            .status(),
            expected
        );
    }
    let rows =
        json_body(send(&pool, "GET", "/user/sessions", Some(&ordinary), json!({})).await).await;
    let session_id = rows[0]["id"].as_i64().unwrap();
    let path = format!("/user/sessions/{session_id}");
    assert_eq!(
        send(&pool, "DELETE", &path, Some(&other), json!({}))
            .await
            .status(),
        404
    );
    let forged = TestSession {
        user_id: ordinary.user_id,
        cookie: ordinary.cookie.clone(),
        csrf: other.csrf.clone(),
    };
    assert_eq!(
        send(&pool, "POST", "/auth/logout", Some(&forged), json!({}))
            .await
            .status(),
        403
    );
    assert_eq!(
        send(&pool, "DELETE", &path, Some(&ordinary), json!({}))
            .await
            .status(),
        204
    );
    assert_eq!(
        send(&pool, "GET", "/user", Some(&ordinary), json!({}))
            .await
            .status(),
        401
    );
    assert_eq!(
        send(&pool, "POST", "/auth/logout", Some(&other), json!({}))
            .await
            .status(),
        204
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn throttling_lockout_and_session_expiry(pool: PgPool) {
    let actor = signed_in(&pool, false, false).await;
    let email = db::account(&pool, actor.user_id).await.unwrap().email;
    for _ in 0..10 {
        assert!(
            db::throttle(&pool, &email, db::Limit::STRICT)
                .await
                .unwrap()
                .allowed
        );
    }
    assert!(
        !db::throttle(&pool, &email, db::Limit::STRICT)
            .await
            .unwrap()
            .allowed
    );
    sqlx::query!(
        "UPDATE rate_limit_buckets SET updated_at=now()-interval '15 minutes' WHERE key=$1",
        email
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(
        db::throttle(&pool, &email, db::Limit::STRICT)
            .await
            .unwrap()
            .allowed
    );
    for _ in 0..20 {
        db::failed(&pool, Some(actor.user_id)).await.unwrap();
    }
    assert!(
        !db::credentials(&pool, &email)
            .await
            .unwrap()
            .unwrap()
            .active
    );
    let lock =
        sqlx::query!("SELECT id FROM jobs WHERE kind='send_email' AND payload->>'event'='lock'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(lock.len(), 1);
    sqlx::query!(
        "UPDATE sessions SET last_seen_at=now()-interval '7 days' WHERE user_id=$1",
        actor.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        send(&pool, "GET", "/user", Some(&actor), json!({}))
            .await
            .status(),
        401
    );
    let expired = signed_in(&pool, false, false).await;
    sqlx::query!(
        "UPDATE sessions SET expires_at=now() WHERE user_id=$1",
        expired.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        send(&pool, "GET", "/user", Some(&expired), json!({}))
            .await
            .status(),
        401
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn reset_is_private_one_time_and_revokes_all_sessions(pool: PgPool) {
    let _argon = crate::identity::tests::argon_serial().await;
    let _ = KEY.set(MasterKey::generate().unwrap());
    let session = signed_in(&pool, false, true).await;
    sqlx::query!(
        "UPDATE users SET email_verified_at=now() WHERE id=$1",
        session.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    let account = db::account(&pool, session.user_id).await.unwrap();
    let path = "/auth/password/forgot";
    for email in ["absent@example.test", &account.email] {
        assert_eq!(
            send(&pool, "POST", path, None, json!({"email":email}))
                .await
                .status(),
            204
        );
    }
    let jobs = sqlx::query!(
        "SELECT payload FROM jobs WHERE kind='send_email' AND payload->>'event'='reset'"
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(jobs.len(), 1);
    let nonce = jobs[0].payload["nonce"].as_str().unwrap();
    let key = master().await.unwrap();
    let token = key.reset_token(nonce).unwrap();
    assert!(token.expose_secret() != key.invite_token(nonce).unwrap().expose_secret());
    assert!(!jobs[0].payload.to_string().contains(token.expose_secret()));
    let path = "/auth/password/reset";
    let pass = crypto::token().unwrap();
    let body = json!({"token":token.expose_secret(),"password":pass.expose_secret()});
    assert_eq!(
        send(&pool, "POST", path, None, body.clone()).await.status(),
        204
    );
    assert_eq!(
        send(&pool, "GET", "/user", Some(&session), json!({}))
            .await
            .status(),
        401
    );
    assert_eq!(send(&pool, "POST", path, None, body).await.status(), 404);
    let input = json!({"login":account.email,"password":pass.expose_secret()});
    assert_eq!(
        send(&pool, "POST", "/auth/login", None, input)
            .await
            .status(),
        200
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn invitation_login_rotation_replay_and_recovery(pool: PgPool) {
    let _argon = crate::identity::tests::argon_serial().await;
    let _ = KEY.set(MasterKey::generate().unwrap());
    let invite = crypto::token().unwrap();
    let pass = crypto::token().unwrap();
    let account = db::invite(
        &pool,
        None,
        "owner",
        "owner@example.test",
        "Owner",
        &digest(invite.expose_secret()),
        None,
    )
    .await
    .unwrap();
    let accepted = send(
        &pool,
        "POST",
        &format!("/auth/invitations/{}/accept", invite.expose_secret()),
        None,
        json!({"password":pass.expose_secret()}),
    )
    .await;
    assert_eq!(accepted.status(), 200);
    let consumed = send(
        &pool,
        "POST",
        &format!("/auth/invitations/{}/accept", invite.expose_secret()),
        None,
        json!({"password":pass.expose_secret()}),
    )
    .await;
    assert_eq!(consumed.status(), 404);
    let signed = cookies(&accepted, account.id);
    let elevated = send(
        &pool,
        "POST",
        "/auth/sudo",
        Some(&signed),
        json!({"password":pass.expose_secret()}),
    )
    .await;
    assert_eq!(elevated.status(), 204);
    let active = cookies(&elevated, account.id);
    assert!(active.cookie != signed.cookie);
    assert_eq!(
        send(&pool, "GET", "/user", Some(&signed), json!({}))
            .await
            .status(),
        401
    );
    let setup =
        json_body(send(&pool, "POST", "/user/totp/setup", Some(&active), json!({})).await).await;
    let otp = totp_rs::TOTP::from_url(setup["otpauth_uri"].as_str().unwrap()).unwrap();
    let code = otp.generate_current().unwrap();
    let enabled = send(
        &pool,
        "POST",
        "/user/totp/enable",
        Some(&active),
        json!({"code":code}),
    )
    .await;
    let codes = json_body(enabled).await;
    assert_eq!(codes["recovery_codes"].as_array().unwrap().len(), 10);
    let login = json!({"login":"OWNER","password":pass.expose_secret()});
    let challenge = send(&pool, "POST", "/auth/login", None, login.clone()).await;
    let pending = cookies(&challenge, account.id);
    assert_eq!(json_body(challenge).await["mfa_required"], true);
    assert_eq!(
        send(&pool, "GET", "/user", Some(&pending), json!({}))
            .await
            .status(),
        401
    );
    assert_eq!(
        send(
            &pool,
            "POST",
            "/auth/mfa/totp",
            Some(&pending),
            json!({"code":code})
        )
        .await
        .status(),
        401
    );
    let recovery = json!({"code":codes["recovery_codes"][0]});
    let recovered = send(
        &pool,
        "POST",
        "/auth/mfa/recovery",
        Some(&pending),
        recovery.clone(),
    )
    .await;
    assert_eq!(recovered.status(), 200);
    assert_eq!(
        send(&pool, "GET", "/user", Some(&pending), json!({}))
            .await
            .status(),
        401
    );
    let second = cookies(
        &send(&pool, "POST", "/auth/login", None, login).await,
        account.id,
    );
    assert_eq!(
        send(&pool, "POST", "/auth/mfa/recovery", Some(&second), recovery)
            .await
            .status(),
        401
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let valid = send(
        &pool,
        "POST",
        "/auth/mfa/totp",
        Some(&second),
        json!({"code":otp.generate(now+30)}),
    )
    .await;
    assert_eq!(valid.status(), 200);
}

#[test]
fn forwarded_ip_requires_the_configured_peer() {
    let (mut parts, _) = axum::http::Request::builder()
        .header("x-bigit-client-ip", "2001:db8::1")
        .body(())
        .unwrap()
        .into_parts();
    let peer: std::net::SocketAddr = "192.0.2.1:443".parse().unwrap();
    parts.extensions.insert(axum::extract::ConnectInfo(peer));
    assert_eq!(super::client_ip(&parts), peer.ip());
    parts
        .extensions
        .insert(super::TrustedProxy(Some("192.0.2.2".parse().unwrap())));
    assert_eq!(super::client_ip(&parts), peer.ip());
    parts
        .extensions
        .insert(super::TrustedProxy(Some(peer.ip())));
    assert_eq!(super::client_ip(&parts).to_string(), "2001:db8::1");
    parts
        .headers
        .insert("x-bigit-client-ip", "192.0.2.4,192.0.2.2".parse().unwrap());
    assert_eq!(super::client_ip(&parts), peer.ip());
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn limit_headers_survive_problem_responses(pool: PgPool) {
    let _ = KEY.set(MasterKey::generate().unwrap());
    for attempt in 1..=11 {
        let response = crate::authorization_tests::request(
            &pool,
            "POST",
            "/auth/password/forgot",
            None,
            None,
            json!({"email":"missing@example.test"}),
        )
        .await;
        assert_eq!(response.headers()["ratelimit-limit"], "10");
        assert_eq!(
            response.headers()["ratelimit-remaining"],
            (10 - attempt).max(0).to_string()
        );
        if attempt == 11 {
            assert_eq!(response.status(), 429);
            assert_eq!(
                response.headers()["retry-after"],
                response.headers()["ratelimit-reset"]
            );
        } else {
            assert!(response.status().is_success())
        }
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn audited_read_only_impersonation(pool: PgPool) {
    let admin = signed_in(&pool, true, true).await;
    let stale = signed_in(&pool, true, false).await;
    let target = signed_in(&pool, false, true).await;
    let path = format!("/admin/users/{}/impersonate", target.user_id);
    for (viewer, status) in [(None, 404), (Some(&target), 404), (Some(&stale), 403)] {
        assert_eq!(
            send(&pool, "POST", &path, viewer, json!({})).await.status(),
            status
        );
    }
    assert_eq!(
        send(
            &pool,
            "POST",
            &format!("/admin/users/{}/impersonate", stale.user_id),
            Some(&admin),
            json!({})
        )
        .await
        .status(),
        404
    );
    let response = send(&pool, "POST", &path, Some(&admin), json!({})).await;
    assert_eq!(response.status(), 204);
    let session = cookies(&response, target.user_id);
    assert_eq!(
        send(&pool, "GET", "/user", Some(&admin), json!({}))
            .await
            .status(),
        401
    );
    let me = json_body(send(&pool, "GET", "/user", Some(&session), json!({})).await).await;
    assert_eq!(me["id"], target.user_id);
    assert_eq!(me["impersonator_id"], admin.user_id);
    let list =
        json_body(send(&pool, "GET", "/user/sessions", Some(&target), json!({})).await).await;
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .any(|row| row["impersonator_id"] == admin.user_id)
    );
    let events = sqlx::query!(
        "SELECT actor_id,entity_id FROM audit_events WHERE action='admin.impersonate'"
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(
        (events[0].actor_id, events[0].entity_id),
        (Some(admin.user_id), Some(target.user_id))
    );
    assert_eq!(
        send(
            &pool,
            "POST",
            "/auth/sudo",
            Some(&session),
            json!({"password":""})
        )
        .await
        .status(),
        403
    );
    assert_eq!(
        crate::authorization_tests::request(
            &pool,
            "POST",
            "/groups",
            Some(&session),
            None,
            json!({"name":"Team","path":"team"})
        )
        .await
        .status(),
        403
    );
    assert_eq!(
        send(&pool, "POST", "/auth/logout", Some(&session), json!({}))
            .await
            .status(),
        204
    );
    assert_eq!(
        send(&pool, "GET", "/user", Some(&session), json!({}))
            .await
            .status(),
        401
    );
}

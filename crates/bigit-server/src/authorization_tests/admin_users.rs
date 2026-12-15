//! Admin user management (ADM-1): authorization of every admin user route, the access
//! level and profile edits with their safety rules, concurrent demotions, deletion with
//! the Ghost User, invitation resends and the list filters.
use super::*;
use crate::identity::tests::master_key;
use bigit_crypto::digest;
use secrecy::ExposeSecret;

/// A read-only impersonation session of `target` started by `admin`.
async fn impersonation(pool: &PgPool, admin: i64, target: i64) -> TestSession {
    let session = bigit_crypto::token().unwrap();
    let csrf = bigit_crypto::token().unwrap();
    sqlx::query!(
        "INSERT INTO sessions(user_id,impersonator_id,token_hash,csrf_hash,mfa_verified,expires_at)
         VALUES ($1,$2,$3,$4,true,now()+interval '10 minutes')",
        target,
        admin,
        &digest(session.expose_secret())[..],
        &digest(csrf.expose_secret())[..]
    )
    .execute(pool)
    .await
    .unwrap();
    TestSession {
        user_id: target,
        cookie: format!(
            "__Host-bigit_session={}; __Host-bigit_csrf={}",
            session.expose_secret(),
            csrf.expose_secret()
        ),
        csrf: csrf.expose_secret().into(),
    }
}

async fn status(
    pool: &PgPool,
    method: &str,
    path: &str,
    session: Option<&TestSession>,
    body: Value,
) -> u16 {
    request(pool, method, path, session, None, body)
        .await
        .status()
        .as_u16()
}

async fn username(pool: &PgPool, id: i64) -> String {
    sqlx::query_scalar!(
        r#"SELECT username::text AS "u!" FROM users WHERE id=$1"#,
        id
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn audits(pool: &PgPool, action: &str, id: i64) -> Vec<Value> {
    sqlx::query_scalar!(
        "SELECT details FROM audit_events WHERE action=$1 AND entity_type='user' AND entity_id=$2 ORDER BY id",
        action,
        id
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn mails(pool: &PgPool, id: i64, event: &str) -> i64 {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM jobs WHERE kind='send_email' AND payload->>'event'=$2
        AND (payload->>'user_id')::bigint=$1"#,
        id,
        event
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn active_admins(pool: &PgPool) -> i64 {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM users WHERE is_admin AND state='active' AND NOT is_bot"#
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn admin_user_routes_matrix(pool: PgPool) {
    // Email notices and invitations are sealed with the master key.
    let _ = master_key();
    let admin = signed_in(&pool, true, true).await;
    let ordinary = signed_in(&pool, false, true).await;
    let stale = signed_in(&pool, true, false).await;
    let target = signed_in(&pool, false, false).await;
    let token = tokens::token_of(&pool, admin.user_id, &["api"], "live").await;
    let impersonating = impersonation(&pool, admin.user_id, target.user_id).await;
    let id = target.user_id;
    let name = username(&pool, id).await;
    let routes = [
        ("GET", "/admin/users?search=user".to_string(), json!(null)),
        ("GET", format!("/admin/users/{id}"), json!(null)),
        (
            "PATCH",
            format!("/admin/users/{id}"),
            json!({"name":"Renamed"}),
        ),
        (
            "POST",
            format!("/admin/users/{id}/resend_invite"),
            json!(null),
        ),
        (
            "DELETE",
            format!("/admin/users/{id}"),
            json!({"confirm":name}),
        ),
    ];
    for (method, path, body) in &routes {
        // Hidden from everyone but administrators (anonymous included), as every admin
        // route; a personal access token is not a credential here (answered as anonymous).
        assert_eq!(
            status(&pool, method, path, None, body.clone()).await,
            404,
            "{method} {path}"
        );
        assert_eq!(
            status(&pool, method, path, Some(&ordinary), body.clone()).await,
            404,
            "{method} {path}"
        );
        assert_eq!(
            request(&pool, method, path, None, Some(&token), body.clone())
                .await
                .status(),
            404,
            "{method} {path} with a token"
        );
        // An administrator outside the sudo window must re-authenticate.
        assert_eq!(
            status(&pool, method, path, Some(&stale), body.clone()).await,
            403,
            "{method} {path}"
        );
        // A read-only impersonation session: writes are refused, admin reads are hidden.
        assert_eq!(
            status(&pool, method, path, Some(&impersonating), body.clone()).await,
            if *method == "GET" { 404 } else { 403 },
            "{method} {path} impersonating"
        );
    }
    // The lowest allowed role: an administrator in sudo mode.
    assert_eq!(
        status(&pool, "GET", &routes[0].1, Some(&admin), json!(null)).await,
        200
    );
    let detail =
        ok(request(&pool, "GET", &routes[1].1, Some(&admin), None, Value::Null).await).await;
    assert_eq!(detail["username"], name);
    assert_eq!(detail["is_admin"], false);
    assert!(detail.get("password_hash").is_none());
    assert_eq!(
        ok(request(
            &pool,
            "PATCH",
            &routes[2].1,
            Some(&admin),
            None,
            routes[2].2.clone()
        )
        .await)
        .await["name"],
        "Renamed"
    );
    // Not pending: nothing to resend.
    assert_eq!(
        status(&pool, "POST", &routes[3].1, Some(&admin), json!(null)).await,
        404
    );
    assert_eq!(
        status(
            &pool,
            "DELETE",
            &routes[4].1,
            Some(&admin),
            routes[4].2.clone()
        )
        .await,
        204
    );
    for (method, path, body) in &routes[1..] {
        assert_eq!(
            status(&pool, method, path, Some(&admin), body.clone()).await,
            404,
            "{method} {path} after deletion"
        );
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn access_level_and_profile_edits(pool: PgPool) {
    // Email notices and invitations are sealed with the master key.
    let _ = master_key();
    let admin = signed_in(&pool, true, true).await;
    let target = signed_in(&pool, false, true).await;
    let other = signed_in(&pool, false, false).await;
    let id = target.user_id;
    let path = format!("/admin/users/{id}");
    // Unknown fields (and other bodies that don't deserialize) answer 422, as on every
    // JSON route; nothing to change and invalid values answer 400.
    assert_eq!(
        status(
            &pool,
            "PATCH",
            &path,
            Some(&admin),
            json!({"is_admin":true,"projects_limit":10})
        )
        .await,
        422
    );
    for body in [
        json!({}),
        json!({"username":"bad name"}),
        json!({"username":"ghost"}),
        json!({"email":"not-an-address"}),
        json!({"name":"   "}),
    ] {
        assert_eq!(
            status(&pool, "PATCH", &path, Some(&admin), body.clone()).await,
            400,
            "{body}"
        );
    }
    // Promote: the user can open the admin area at once; audited and notified.
    let promoted = ok(request(
        &pool,
        "PATCH",
        &path,
        Some(&admin),
        None,
        json!({"is_admin":true}),
    )
    .await)
    .await;
    assert_eq!(promoted["is_admin"], true);
    assert_eq!(audits(&pool, "user.admin_granted", id).await.len(), 1);
    assert_eq!(mails(&pool, id, "admin_granted").await, 1);
    assert_eq!(
        status(&pool, "GET", "/admin/users", Some(&target), json!(null)).await,
        200
    );
    // Self-demotion is refused, whatever else the request changes.
    assert_eq!(
        status(
            &pool,
            "PATCH",
            &format!("/admin/users/{}", admin.user_id),
            Some(&admin),
            json!({"is_admin":false,"name":"Me"})
        )
        .await,
        409
    );
    assert!(
        sqlx::query_scalar!(
            r#"SELECT is_admin AS "a!" FROM users WHERE id=$1"#,
            admin.user_id
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    );
    // An impersonation the promoted administrator starts, then demotion: the sudo window
    // and the impersonation end, and the admin area is hidden again.
    let started = impersonation(&pool, id, other.user_id).await;
    assert_eq!(
        status(&pool, "GET", "/user", Some(&started), json!(null)).await,
        200
    );
    let demoted = ok(request(
        &pool,
        "PATCH",
        &path,
        Some(&admin),
        None,
        json!({"is_admin":false}),
    )
    .await)
    .await;
    assert_eq!(demoted["is_admin"], false);
    assert_eq!(audits(&pool, "user.admin_revoked", id).await.len(), 1);
    assert_eq!(mails(&pool, id, "admin_revoked").await, 1);
    assert_eq!(
        status(&pool, "GET", "/user", Some(&started), json!(null)).await,
        401
    );
    let sudo = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM sessions WHERE user_id=$1 AND sudo_until IS NOT NULL"#,
        id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(sudo, 0);
    assert_eq!(
        status(&pool, "GET", "/admin/users", Some(&target), json!(null)).await,
        404
    );
    // Profile fields: the personal namespace follows the username; the audit event names
    // the changed fields only.
    let fresh = format!(
        "renamed-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let email = format!("{fresh}@example.test");
    sqlx::query!(
        "INSERT INTO namespaces(kind,path,full_path,owner_user_id,depth)
        SELECT 'user',lower(username::text)::citext,lower(username::text)::citext,id,1 FROM users WHERE id=$1",
        id
    )
    .execute(&pool)
    .await
    .unwrap();
    let edited = ok(request(
        &pool,
        "PATCH",
        &path,
        Some(&admin),
        None,
        json!({"name":"New Name","username":fresh,"email":email}),
    )
    .await)
    .await;
    assert_eq!(edited["username"], fresh.as_str());
    assert_eq!(edited["email"], email.as_str());
    let details = audits(&pool, "user.updated", id).await;
    assert_eq!(
        details.last().unwrap(),
        &json!({"fields":["name","username","email"]})
    );
    assert!(!details.last().unwrap().to_string().contains(&email));
    let namespace = sqlx::query_scalar!(
        r#"SELECT full_path::text AS "p!" FROM namespaces WHERE kind='user' AND owner_user_id=$1"#,
        id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(namespace, fresh);
    // The address set by an administrator is confirmed; sessions end; both addresses hear of it.
    let verified = sqlx::query_scalar!(
        r#"SELECT (email_verified_at IS NOT NULL) AS "v!" FROM users WHERE id=$1"#,
        id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(verified);
    assert_eq!(
        status(&pool, "GET", "/user", Some(&target), json!(null)).await,
        401
    );
    assert_eq!(mails(&pool, id, "email_changed").await, 1);
    assert_eq!(mails(&pool, id, "email_set_by_admin").await, 1);
    let sealed = sqlx::query_scalar!(
        r#"SELECT payload::text AS "p!" FROM jobs WHERE payload->>'event'='email_changed' AND (payload->>'user_id')::bigint=$1"#,
        id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!sealed.contains("@example.test"));
    // Taken username or address.
    let taken = username(&pool, other.user_id).await;
    assert_eq!(
        status(
            &pool,
            "PATCH",
            &path,
            Some(&admin),
            json!({"username":taken})
        )
        .await,
        409
    );
    assert_eq!(
        status(
            &pool,
            "PATCH",
            &path,
            Some(&admin),
            json!({"email":format!("{taken}@example.test")})
        )
        .await,
        409
    );
    // Bot accounts are never edited, so never made administrators.
    let bots = sqlx::query_scalar!("SELECT id FROM users WHERE is_bot ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(bots.len(), 2, "bigit-bot and the ghost");
    for bot in bots {
        for body in [json!({"is_admin":true}), json!({"name":"Human"})] {
            assert_eq!(
                status(
                    &pool,
                    "PATCH",
                    &format!("/admin/users/{bot}"),
                    Some(&admin),
                    body
                )
                .await,
                409
            );
        }
    }
    assert_eq!(
        status(
            &pool,
            "PATCH",
            "/admin/users/999999",
            Some(&admin),
            json!({"name":"X"})
        )
        .await,
        404
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn concurrent_demotions_keep_an_administrator(pool: PgPool) {
    // Email notices and invitations are sealed with the master key.
    let _ = master_key();
    for _ in 0..3 {
        sqlx::query!("UPDATE users SET is_admin=false WHERE is_admin")
            .execute(&pool)
            .await
            .unwrap();
        let a = signed_in(&pool, true, true).await;
        let b = signed_in(&pool, true, true).await;
        assert_eq!(active_admins(&pool).await, 2);
        let (pa, pb) = (
            format!("/admin/users/{}", a.user_id),
            format!("/admin/users/{}", b.user_id),
        );
        let (x, y) = tokio::join!(
            request(
                &pool,
                "PATCH",
                &pb,
                Some(&a),
                None,
                json!({"is_admin":false})
            ),
            request(
                &pool,
                "PATCH",
                &pa,
                Some(&b),
                None,
                json!({"is_admin":false})
            ),
        );
        let mut codes = [x.status().as_u16(), y.status().as_u16()];
        codes.sort();
        assert_eq!(codes[0], 200, "{codes:?}");
        assert!(matches!(codes[1], 404 | 409), "{codes:?}");
        assert_eq!(active_admins(&pool).await, 1);
        // The same for blocking each other.
        sqlx::query!(
            "UPDATE users SET is_admin=true WHERE id=ANY($1)",
            &[a.user_id, b.user_id][..]
        )
        .execute(&pool)
        .await
        .unwrap();
        let (ba, bb) = (format!("{pa}/block"), format!("{pb}/block"));
        let (x, y) = tokio::join!(
            request(&pool, "POST", &bb, Some(&a), None, Value::Null),
            request(&pool, "POST", &ba, Some(&b), None, Value::Null),
        );
        let mut codes = [x.status().as_u16(), y.status().as_u16()];
        codes.sort();
        assert_eq!(codes[0], 204, "{codes:?}");
        // The loser is refused, or its session already ended with the block (401/403).
        assert!(matches!(codes[1], 401 | 403 | 404 | 409), "{codes:?}");
        assert_eq!(active_admins(&pool).await, 1);
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn self_protection(pool: PgPool) {
    let admin = signed_in(&pool, true, true).await;
    let me = format!("/admin/users/{}", admin.user_id);
    let name = username(&pool, admin.user_id).await;
    assert_eq!(
        status(&pool, "DELETE", &me, Some(&admin), json!({"confirm":name})).await,
        409
    );
    assert_eq!(
        status(
            &pool,
            "POST",
            &format!("{me}/block"),
            Some(&admin),
            json!(null)
        )
        .await,
        400
    );
    assert_eq!(
        status(&pool, "PATCH", &me, Some(&admin), json!({"is_admin":false})).await,
        409
    );
    // Editing one's own profile is allowed.
    assert_eq!(
        status(&pool, "PATCH", &me, Some(&admin), json!({"name":"Root"})).await,
        200
    );
    assert_eq!(active_admins(&pool).await, 1);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn delete_moves_contributions_to_the_ghost(pool: PgPool) {
    let _ = master_key();
    let admin = signed_in(&pool, true, true).await;
    let owner = signed_in(&pool, false, true).await;
    let target = signed_in(&pool, false, true).await;
    let id = target.user_id;
    let name = username(&pool, id).await;
    let email = format!("{name}@example.test");
    let path = format!("/admin/users/{id}");
    // A group the target owns alone blocks the deletion.
    let solo = ok(request(
        &pool,
        "POST",
        "/groups",
        Some(&target),
        None,
        json!({"name":"Solo","path":"solo"}),
    )
    .await)
    .await;
    let team = ok(request(
        &pool,
        "POST",
        "/groups",
        Some(&owner),
        None,
        json!({"name":"Team","path":"team"}),
    )
    .await)
    .await;
    let project = ok(request(
        &pool,
        "POST",
        "/projects",
        Some(&owner),
        None,
        json!({"name":"app","path":"app","namespace_id":team["namespace_id"],"visibility":"private"}),
    )
    .await)
    .await;
    let project_id = project["id"].as_i64().unwrap();
    sqlx::query!(
        "INSERT INTO members(user_id,source_type,source_id,access_level) VALUES($1,'project',$2,30)",
        id,
        project_id
    )
    .execute(&pool)
    .await
    .unwrap();
    // Contributions and credentials.
    let issue = sqlx::query_scalar!(
        "INSERT INTO issues(project_id,iid,title,author_id,closed_by_id) VALUES($1,1,'Kept',$2,$2) RETURNING id",
        project_id,
        id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let discussion = sqlx::query_scalar!(
        "INSERT INTO discussions(project_id,noteable_type,noteable_id) VALUES($1,'issue',$2) RETURNING id",
        project_id,
        issue
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO notes(discussion_id,author_id,body_md) VALUES($1,$2,'A comment')",
        discussion,
        id
    )
    .execute(&pool)
    .await
    .unwrap();
    let token = tokens::token_of(&pool, id, &["api"], "live").await;
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id) VALUES($1,'test.action','user',$1)",
        id
    )
    .execute(&pool)
    .await
    .unwrap();
    let detail = ok(request(&pool, "GET", &path, Some(&admin), None, Value::Null).await).await;
    assert_eq!(detail["personal_access_tokens"], 1);
    assert_eq!(detail["memberships"].as_array().unwrap().len(), 2);
    assert_eq!(
        detail["deletion_blockers"],
        json!([{"kind":"group","id":solo["id"],"full_path":"solo"}])
    );
    assert_eq!(
        status(
            &pool,
            "DELETE",
            &path,
            Some(&admin),
            json!({"confirm":name})
        )
        .await,
        409
    );
    // A second Owner lifts the block; the typed username must match.
    sqlx::query!(
        "INSERT INTO members(user_id,source_type,source_id,access_level) VALUES($1,'group',$2,50)",
        owner.user_id,
        solo["id"].as_i64().unwrap()
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        status(
            &pool,
            "DELETE",
            &path,
            Some(&admin),
            json!({"confirm":"someone-else"})
        )
        .await,
        400
    );
    assert_eq!(
        status(
            &pool,
            "DELETE",
            &path,
            Some(&admin),
            json!({"confirm":name,"extra":1})
        )
        .await,
        422
    );
    assert_eq!(
        status(
            &pool,
            "DELETE",
            &path,
            Some(&admin),
            json!({"confirm":name})
        )
        .await,
        204
    );
    // Contributions stay, attributed to the ghost.
    let ghost = sqlx::query_scalar!("SELECT id FROM users WHERE is_ghost")
        .fetch_one(&pool)
        .await
        .unwrap();
    let kept = sqlx::query!(
        "SELECT author_id,closed_by_id FROM issues WHERE id=$1",
        issue
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((kept.author_id, kept.closed_by_id), (ghost, Some(ghost)));
    let note_author = sqlx::query_scalar!(
        "SELECT author_id FROM notes WHERE discussion_id=$1",
        discussion
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(note_author, ghost);
    // Credentials, sessions, memberships and the personal namespace are gone.
    for (table, n) in [
        (
            "users",
            sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM users WHERE id=$1"#, id)
                .fetch_one(&pool)
                .await
                .unwrap(),
        ),
        (
            "sessions",
            sqlx::query_scalar!(
                r#"SELECT count(*) AS "n!" FROM sessions WHERE user_id=$1"#,
                id
            )
            .fetch_one(&pool)
            .await
            .unwrap(),
        ),
        (
            "tokens",
            sqlx::query_scalar!(
                r#"SELECT count(*) AS "n!" FROM personal_access_tokens WHERE user_id=$1"#,
                id
            )
            .fetch_one(&pool)
            .await
            .unwrap(),
        ),
        (
            "members",
            sqlx::query_scalar!(
                r#"SELECT count(*) AS "n!" FROM members WHERE user_id=$1"#,
                id
            )
            .fetch_one(&pool)
            .await
            .unwrap(),
        ),
        (
            "namespaces",
            sqlx::query_scalar!(
                r#"SELECT count(*) AS "n!" FROM namespaces WHERE owner_user_id=$1"#,
                id
            )
            .fetch_one(&pool)
            .await
            .unwrap(),
        ),
    ] {
        assert_eq!(n, 0, "{table}");
    }
    assert_eq!(
        request(&pool, "GET", "/groups", None, Some(&token), Value::Null)
            .await
            .status(),
        401
    );
    // The audit log is untouched: rows keep the numeric actor id and the chain verifies.
    let kept_audit = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM audit_events WHERE actor_id=$1 AND action='test.action'"#,
        id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kept_audit, 1);
    assert_eq!(
        audits(&pool, "user.deleted", id).await,
        vec![json!({"username":name})]
    );
    assert!(
        bigit_db::audit_chain::verify(&pool, 1000)
            .await
            .unwrap()
            .intact()
    );
    // The username and address are free again.
    let again = ok(request(
        &pool,
        "POST",
        "/admin/users",
        Some(&admin),
        None,
        json!({"username":name,"email":email,"name":"Again"}),
    )
    .await)
    .await;
    assert_eq!(again["username"], name.as_str());
    // Bots and the ghost cannot be deleted; the ghost is shown as such.
    let ghost_detail = ok(request(
        &pool,
        "GET",
        &format!("/admin/users/{ghost}"),
        Some(&admin),
        None,
        Value::Null,
    )
    .await)
    .await;
    assert_eq!(
        (
            ghost_detail["is_ghost"].as_bool(),
            ghost_detail["is_bot"].as_bool()
        ),
        (Some(true), Some(true))
    );
    assert_eq!(
        status(
            &pool,
            "DELETE",
            &format!("/admin/users/{ghost}"),
            Some(&admin),
            json!({"confirm":ghost_detail["username"]})
        )
        .await,
        409
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn pending_users_resend_and_delete(pool: PgPool) {
    let _ = master_key();
    let admin = signed_in(&pool, true, true).await;
    let invited = ok(request(
        &pool,
        "POST",
        "/admin/users",
        Some(&admin),
        None,
        json!({"username":"invitee","email":"invitee@example.test","name":"Invitee"}),
    )
    .await)
    .await;
    let id = invited["id"].as_i64().unwrap();
    let detail = ok(request(
        &pool,
        "GET",
        &format!("/admin/users/{id}"),
        Some(&admin),
        None,
        Value::Null,
    )
    .await)
    .await;
    assert_eq!(detail["state"], "pending");
    assert!(detail["invitation_expires_at"].is_string());
    assert_eq!(
        status(
            &pool,
            "POST",
            &format!("/admin/users/{id}/resend_invite"),
            Some(&admin),
            json!(null)
        )
        .await,
        204
    );
    let live = sqlx::query_scalar!(
        r#"SELECT count(*) FILTER (WHERE expires_at>now()) AS "n!" FROM invitations WHERE target_type='user' AND target_id=$1"#,
        id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(live, 1, "earlier links stop working");
    let hashes = sqlx::query_scalar!(
        r#"SELECT count(DISTINCT token_hash) AS "n!" FROM invitations WHERE target_id=$1"#,
        id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(hashes, 2);
    assert_eq!(audits(&pool, "user.invitation_resent", id).await.len(), 1);
    assert_eq!(
        status(
            &pool,
            "DELETE",
            &format!("/admin/users/{id}"),
            Some(&admin),
            json!({"confirm":"invitee"})
        )
        .await,
        204
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn list_filters_search_and_order(pool: PgPool) {
    let admin = signed_in(&pool, true, true).await;
    let blocked = signed_in(&pool, false, false).await;
    let enrolled = signed_in(&pool, false, false).await;
    sqlx::query!(
        "UPDATE users SET state='blocked' WHERE id=$1",
        blocked.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE users SET totp_enabled_at=now(),totp_secret_enc='\\x00' WHERE id=$1",
        enrolled.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    async fn get(pool: &PgPool, admin: &TestSession, q: &str) -> Response {
        request(
            pool,
            "GET",
            &format!("/admin/users{q}"),
            Some(admin),
            None,
            Value::Null,
        )
        .await
    }
    async fn ids(pool: &PgPool, admin: &TestSession, q: &str) -> Vec<i64> {
        let v = ok(get(pool, admin, q).await).await;
        v.as_array()
            .unwrap()
            .iter()
            .map(|u| u["id"].as_i64().unwrap())
            .collect()
    }
    // Newest first by default; ascending on request; people only unless bots=true.
    assert_eq!(
        ids(&pool, &admin, "").await,
        vec![enrolled.user_id, blocked.user_id, admin.user_id]
    );
    assert_eq!(
        ids(&pool, &admin, "?sort=asc&order_by=id").await,
        vec![admin.user_id, blocked.user_id, enrolled.user_id]
    );
    let bots = ok(get(&pool, &admin, "?bots=true").await).await;
    assert!(bots.as_array().unwrap().iter().all(|u| u["is_bot"] == true));
    assert_eq!(bots.as_array().unwrap().len(), 2);
    assert_eq!(
        ids(&pool, &admin, "?state=blocked").await,
        vec![blocked.user_id]
    );
    assert_eq!(
        ids(&pool, &admin, "?admins=true").await,
        vec![admin.user_id]
    );
    assert_eq!(
        ids(&pool, &admin, "?two_factor=enabled").await,
        vec![enrolled.user_id]
    );
    assert_eq!(
        ids(&pool, &admin, "?two_factor=disabled&sort=asc").await,
        vec![admin.user_id, blocked.user_id]
    );
    let name = username(&pool, blocked.user_id).await;
    assert_eq!(
        ids(&pool, &admin, &format!("?username={}", name.to_uppercase())).await,
        vec![blocked.user_id]
    );
    // Prefix of the username, name or e-mail address (case-insensitive); `%` is literal.
    assert_eq!(
        ids(
            &pool,
            &admin,
            &format!("?search={}", &name.to_uppercase()[..20])
        )
        .await,
        vec![blocked.user_id]
    );
    assert!(ids(&pool, &admin, "?search=%25").await.is_empty());
    // Keyset pages.
    let first = get(&pool, &admin, "?per_page=2").await;
    let next = first.headers()["x-next-cursor"]
        .to_str()
        .unwrap()
        .to_string();
    assert_eq!(ok(first).await.as_array().unwrap().len(), 2);
    assert_eq!(
        ids(&pool, &admin, &format!("?per_page=2&cursor={next}")).await,
        vec![admin.user_id]
    );
    for bad in [
        "?state=deactivated",
        "?two_factor=maybe",
        "?order_by=name",
        "?sort=up",
        "?search=",
        "?unknown=1",
        "?per_page=0",
    ] {
        assert_eq!(get(&pool, &admin, bad).await.status(), 400, "{bad}");
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn application_role_can_delete_users(pool: PgPool) {
    let row = sqlx::query!(
        r#"SELECT has_table_privilege('bigit_app','users','DELETE') AS "users!",
        has_table_privilege('bigit_app','namespaces','DELETE') AS "namespaces!",
        has_column_privilege('bigit_app','events','actor_id','UPDATE') AS "events!",
        has_table_privilege('bigit_app','audit_events','UPDATE') AS "audit_update!",
        has_table_privilege('bigit_app','audit_events','DELETE') AS "audit_delete!""#
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(row.users && row.namespaces && row.events);
    assert!(!row.audit_update && !row.audit_delete);
}

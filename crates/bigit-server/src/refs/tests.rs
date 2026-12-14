use super::*;
use crate::{
    authorization_tests::request,
    identity::tests::{TestSession, signed_in},
};
use axum::body::to_bytes;
use bigit_git::repo;
use serde_json::{Value, json};
use std::path::Path as FsPath;

async fn ok(response: Response) -> Value {
    assert_eq!(response.status(), 200);
    serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

async fn fixture(pool: &PgPool, owner: &TestSession) -> i64 {
    let team = namespaces::create_group(pool, owner.user_id, None, "Team".into(), "team")
        .await
        .unwrap();
    namespaces::create_project(
        pool,
        owner.user_id,
        team,
        "Code".into(),
        "code",
        "private".into(),
    )
    .await
    .unwrap()
    .id
}
fn git(root: &FsPath, args: &[&str]) -> String {
    let result = repo::command(root)
        .env("GIT_AUTHOR_NAME", "Contributor")
        .env("GIT_AUTHOR_EMAIL", "contributor@example.test")
        .env("GIT_COMMITTER_NAME", "Contributor")
        .env("GIT_COMMITTER_EMAIL", "contributor@example.test")
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

fn rule() -> Value {
    json!({"kind":"branch","pattern":"release/*","push_access_level":30,"merge_access_level":40,
           "allow_force_push":false,"allow_delete":false,"require_signed_commits":false,
           "required_approvals":0,"code_owner_approval":false})
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn ref_policy_and_git_mutations(pool: PgPool) {
    sqlx::query!("SELECT setval(pg_get_serial_sequence('projects','id'),99001,false)")
        .fetch_one(&pool)
        .await
        .unwrap();
    let owner = signed_in(&pool, false, false).await;
    let id = fixture(&pool, &owner).await;
    let outsider = signed_in(&pool, false, false).await;
    let guest = signed_in(&pool, false, false).await;
    let reporter = signed_in(&pool, false, false).await;
    let developer = signed_in(&pool, false, false).await;
    let maintainer = signed_in(&pool, false, false).await;
    for (user, level) in [
        (&guest, 10),
        (&reporter, 20),
        (&developer, 30),
        (&maintainer, 40),
    ] {
        namespaces::add_member(&pool, owner.user_id, "project", id, user.user_id, level)
            .await
            .unwrap()
            .unwrap();
    }
    let tmp = tempfile::tempdir().unwrap();
    let _storage = storage::test_storage(id, tmp.path());
    let root = storage::root(id).unwrap();
    let tree = git(&root, &["write-tree"]);
    let first = git(&root, &["commit-tree", &tree, "-m", "Initial"]);
    let second = git(&root, &["commit-tree", &tree, "-p", &first, "-m", "Second"]);
    git(&root, &["update-ref", "refs/heads/main", &second]);
    let rules = format!("/projects/{id}/protected_refs");
    let branches = format!("/projects/{id}/repository/branches");
    let tags = format!("/projects/{id}/repository/tags");
    let new = json!({"name":"feature/one","ref_name":"main"});
    for path in [&branches, &tags, &rules] {
        let protection = path == &rules;
        let item = if protection {
            format!("{path}/1")
        } else {
            format!("{path}/feature%2Fone")
        };
        let mut cases = vec![
            ("GET", path.as_str(), Value::Null),
            (
                "POST",
                path.as_str(),
                if protection { rule() } else { new.clone() },
            ),
            ("DELETE", item.as_str(), Value::Null),
        ];
        if protection {
            cases.push(("PATCH", &item, rule()))
        }
        for (verb, uri, body) in cases {
            for actor in [None, Some(&outsider), Some(&guest)] {
                assert_eq!(
                    request(&pool, verb, uri, actor, None, body.clone())
                        .await
                        .status(),
                    404,
                    "{verb} {uri}"
                );
            }
            if verb == "GET" {
                assert_eq!(
                    request(&pool, verb, uri, Some(&reporter), None, body)
                        .await
                        .status(),
                    200
                );
            } else {
                let denied = if protection { &developer } else { &reporter };
                assert_eq!(
                    request(&pool, verb, uri, Some(denied), None, body)
                        .await
                        .status(),
                    403
                );
            }
        }
    }
    for path in [&branches, &tags] {
        let created =
            ok(request(&pool, "POST", path, Some(&developer), None, new.clone()).await).await;
        assert_eq!(created["target"], second);
        assert_eq!(
            request(&pool, "POST", path, Some(&developer), None, new.clone())
                .await
                .status(),
            409
        );
        let list = ok(request(&pool, "GET", path, Some(&reporter), None, Value::Null).await).await;
        assert_eq!(list[0]["name"], "feature/one");
        assert_eq!(
            request(
                &pool,
                "DELETE",
                &format!("{path}/feature%2Fone"),
                Some(&developer),
                None,
                Value::Null
            )
            .await
            .status(),
            204
        );
    }
    assert_eq!(
        request(
            &pool,
            "DELETE",
            &format!("{branches}/main"),
            Some(&owner),
            None,
            Value::Null
        )
        .await
        .status(),
        403
    );
    let created = ok(request(&pool, "POST", &rules, Some(&maintainer), None, rule()).await).await;
    let uri = format!("{rules}/{}", created["id"]);
    let release = json!({"name":"release/one","ref_name":"main"});
    let r = ok(request(&pool, "POST", &branches, Some(&developer), None, release).await).await;
    assert_eq!(r["protected"], true);
    let first_page = request(
        &pool,
        "GET",
        &format!("{branches}?per_page=1"),
        Some(&reporter),
        None,
        Value::Null,
    )
    .await;
    let cursor = first_page.headers()["x-next-cursor"].to_str().unwrap();
    let next = ok(request(
        &pool,
        "GET",
        &format!("{branches}?cursor={cursor}"),
        Some(&reporter),
        None,
        Value::Null,
    )
    .await)
    .await;
    assert_eq!(next[0]["name"], "release/one");
    assert_eq!(
        request(
            &pool,
            "DELETE",
            &format!("{branches}/release%2Fone"),
            Some(&owner),
            None,
            Value::Null
        )
        .await
        .status(),
        403
    );
    let mut input = HookInput {
        user_id: developer.user_id,
        project_id: id,
        updates: vec![RefUpdate {
            old_sha: second.clone(),
            new_sha: first.clone(),
            ref_name: "refs/heads/release/one".into(),
        }],
        push_options: Vec::new(),
    };
    assert!(!pre_receive(&pool, &input, None).await.allowed);
    input.updates[0].old_sha = first;
    input.updates[0].new_sha = second;
    assert!(pre_receive(&pool, &input, None).await.allowed);
    for (field, value) in [
        ("required_approvals", json!(1)),
        ("require_signed_commits", json!(true)),
        ("push_access_level", json!(0)),
    ] {
        let mut updated = rule();
        updated[field] = value;
        ok(request(&pool, "PATCH", &uri, Some(&maintainer), None, updated).await).await;
        assert!(!pre_receive(&pool, &input, None).await.allowed, "{field}");
    }
    // Code-owner approval is not offered: setting it is refused and nothing changes.
    let mut owners = rule();
    owners["code_owner_approval"] = json!(true);
    for (method, target) in [("PATCH", &uri), ("POST", &rules)] {
        assert_eq!(
            request(
                &pool,
                method,
                target,
                Some(&maintainer),
                None,
                owners.clone()
            )
            .await
            .status(),
            400
        );
    }
    let mut overlap = rule();
    overlap["pattern"] = json!("*");
    ok(request(&pool, "POST", &rules, Some(&maintainer), None, overlap).await).await;
    assert!(!pre_receive(&pool, &input, None).await.allowed);
    assert_eq!(
        request(&pool, "DELETE", &uri, Some(&maintainer), None, Value::Null)
            .await
            .status(),
        204
    );
    assert!(pre_receive(&pool, &input, None).await.allowed);
    // A deploy key with write access may push only where no protection rule matches; the
    // `*` rule above lets the Developer push but never a deploy key.
    let parsed = bigit_git::parse_ssh(
        "deploy",
        include_str!("../../../bigit-git/tests/public.pub"),
        None,
    )
    .unwrap();
    bigit_db::deploy_keys::add(
        &pool,
        id,
        owner.user_id,
        bigit_db::deploy_keys::NewKey {
            title: "deploy",
            key_type: &parsed.key_type,
            public_key: &parsed.public_key,
            fingerprint: &parsed.fingerprint,
            expiry: None,
            can_push: true,
        },
    )
    .await
    .unwrap()
    .unwrap();
    let bot = sqlx::query_scalar!(
        r#"SELECT deploy_user_id AS "bot!" FROM ssh_keys WHERE project_id=$1"#,
        id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let as_deploy = HookInput {
        user_id: bot,
        ..input.clone()
    };
    assert!(!pre_receive(&pool, &as_deploy, None).await.allowed);
    let event=sqlx::query!(r#"SELECT count(*) AS "n!" FROM events WHERE actor_id=$1 AND project_id=$2 AND action='push'"#,developer.user_id,id).fetch_one(&pool).await.unwrap();
    assert_eq!(event.n, 5);
    let incoming = root.join("objects/incoming-test");
    std::fs::create_dir(&incoming).unwrap();
    assert!(
        pre_receive(&pool, &input, Some(incoming.clone()))
            .await
            .allowed
    );
    assert!(!pre_receive(&pool, &input, Some(root.clone())).await.allowed);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn transport_credentials_and_inherited_access(pool: PgPool) {
    let _argon = crate::identity::tests::argon_serial().await;
    let owner = signed_in(&pool, false, true).await;
    let id = fixture(&pool, &owner).await;
    let user = signed_in(&pool, false, true).await;
    let parent = namespaces::group(&pool, owner.user_id, namespaces::Lookup::Path("team"))
        .await
        .unwrap()
        .unwrap();
    assert!(
        db::project(&pool, user.user_id, "team/code", false)
            .await
            .unwrap()
            .is_none()
    );
    namespaces::add_member(&pool, owner.user_id, "group", parent.id, user.user_id, 30)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        db::project(&pool, user.user_id, "team/code", true)
            .await
            .unwrap()
            .unwrap()
            .id,
        id
    );
    let password = bigit_crypto::token().unwrap();
    let hash = bigit_crypto::hash_password(password.clone()).await.unwrap();
    let name = sqlx::query!(
        r#"UPDATE users SET password_hash=$2 WHERE id=$1 RETURNING username::text AS "login!""#,
        user.user_id,
        hash.expose_secret()
    )
    .fetch_one(&pool)
    .await
    .unwrap()
    .login;
    assert_eq!(
        basic(&pool, &name, password.clone(), "127.0.0.1", true, id)
            .await
            .unwrap(),
        user.user_id
    );
    sqlx::query!(
        "UPDATE users SET totp_enabled_at=now() WHERE id=$1",
        user.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        basic(&pool, &name, password, "127.0.0.1", false, id).await,
        Err(Status::UNAUTHORIZED)
    );
    let expiry = (time::OffsetDateTime::now_utc() + time::Duration::hours(1))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    let issued = ok(request(
        &pool,
        "POST",
        "/user/tokens",
        Some(&user),
        None,
        json!({"name":"reader","scopes":["read_repository"],"expires_at":expiry}),
    )
    .await)
    .await;
    let token = SecretString::from(issued["token"].as_str().unwrap());
    assert_eq!(
        basic(&pool, &name, token.clone(), "127.0.0.1", false, id)
            .await
            .unwrap(),
        user.user_id
    );
    assert_eq!(
        basic(&pool, &name, token.clone(), "127.0.0.1", true, id).await,
        Err(Status::UNAUTHORIZED)
    );
    bigit_db::tokens::revoke(&pool, user.user_id, issued["info"]["id"].as_i64().unwrap())
        .await
        .unwrap();
    assert_eq!(
        basic(&pool, &name, token, "127.0.0.1", false, id).await,
        Err(Status::UNAUTHORIZED)
    );
}

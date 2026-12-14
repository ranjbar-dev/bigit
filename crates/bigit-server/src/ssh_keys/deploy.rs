//! Deploy keys (AUTH-8): `/projects/{id}/deploy_keys`. Listing needs Maintainer; adding and
//! removing also need sudo mode, like every other credential change. Keys are parsed and
//! validated exactly like user keys, and a fingerprint is either a user key or one
//! project's deploy key (409 otherwise).
use super::{BAD, INTERNAL, Page, Result, parse};
use crate::namespaces::{Authorized, Bucket};
use axum::{
    Json, Router,
    extract::{OriginalUri, Path, Query},
    http::StatusCode as Status,
    response::Response,
};
use bigit_db::{deploy_keys as db, keys};
use bigit_git::parse_ssh;
use bigit_server::contract::{self as api, AddDeployKey, DeployKey};

pub(super) fn register(mut app: Router) -> Router {
    app = api::deploy_keys(app, list);
    app = api::create_deploy_key(app, create);
    api::delete_deploy_key(app, delete)
}

fn json(key: db::DeployKey) -> DeployKey {
    DeployKey {
        id: key.id,
        title: key.title,
        key_type: key.key_type,
        key: key.public_key,
        fingerprint_sha256: key.fingerprint_sha256,
        can_push: key.can_push,
        expires_at: key.expires_at,
        last_used_at: key.last_used_at,
        created_at: key.created_at,
    }
}

/// The project, if the viewer may read it (404 otherwise) and is a Maintainer (403).
async fn maintained(a: &Authorized, id: i64) -> Result<bigit_db::namespaces::Project> {
    let project = a.repository(&id.to_string(), 20).await?;
    if project.level < 40 {
        return Err(Status::FORBIDDEN);
    }
    Ok(project)
}

async fn list(
    a: Authorized,
    Path(id): Path<i64>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    maintained(&a, id).await?;
    let (cursor, count) = page.bounds()?;
    let rows = db::list(&a.pool, id, cursor, count)
        .await
        .map_err(|_| INTERNAL)?;
    page.send(rows.into_iter().map(json).collect(), uri, |k| k.id)
}

async fn create(
    a: Authorized,
    Path(id): Path<i64>,
    Json(input): Json<AddDeployKey>,
) -> Result<Json<DeployKey>> {
    let project = maintained(&a, id).await?;
    if !a.sudo() {
        return Err(Status::FORBIDDEN);
    }
    if project.archived {
        return Err(Status::CONFLICT);
    }
    a.limit(Bucket::DeployKey).await?;
    let can_push = input.can_push;
    let key =
        parse(move || parse_ssh(&input.title, &input.key, input.expires_at.as_deref())).await?;
    let saved = db::add(
        &a.pool,
        id,
        a.viewer,
        db::NewKey {
            title: &key.title,
            key_type: &key.key_type,
            public_key: &key.public_key,
            fingerprint: &key.fingerprint,
            expiry: key.expiry,
            can_push,
        },
    )
    .await
    .map_err(|e| {
        if keys::conflict(&e) {
            Status::CONFLICT
        } else {
            INTERNAL
        }
    })?
    .ok_or(BAD)?;
    Ok(Json(json(saved)))
}

async fn delete(a: Authorized, Path((id, key)): Path<(i64, i64)>) -> Result<Status> {
    maintained(&a, id).await?;
    if !a.sudo() {
        return Err(Status::FORBIDDEN);
    }
    a.limit(Bucket::DeployKey).await?;
    if !db::remove(&a.pool, id, a.viewer, key)
        .await
        .map_err(|_| INTERNAL)?
    {
        return Err(Status::NOT_FOUND);
    }
    Ok(Status::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use crate::authorization_tests::request;
    use crate::identity::tests::signed_in;
    use axum::body::to_bytes;
    use bigit_db::PgPool;
    use serde_json::{Value, json};

    async fn body(response: axum::response::Response) -> Value {
        assert_eq!(response.status(), 200);
        serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap()).unwrap()
    }

    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn deploy_key_matrix(pool: PgPool) {
        let owner = signed_in(&pool, false, true).await;
        let maintainer = signed_in(&pool, false, true).await;
        let unelevated = signed_in(&pool, false, false).await;
        let developer = signed_in(&pool, false, true).await;
        let outsider = signed_in(&pool, false, true).await;
        let group = body(
            request(
                &pool,
                "POST",
                "/groups",
                Some(&owner),
                None,
                json!({"name":"team","path":"team"}),
            )
            .await,
        )
        .await;
        let project = body(
            request(
                &pool,
                "POST",
                "/projects",
                Some(&owner),
                None,
                json!({"name":"Code","path":"code","namespace_id":group["namespace_id"],"visibility":"private"}),
            )
            .await,
        )
        .await;
        let base = format!("/projects/{}", project["id"]);
        for (user, level) in [(&maintainer, 40), (&unelevated, 40), (&developer, 30)] {
            body(
                request(
                    &pool,
                    "POST",
                    &format!("{base}/members"),
                    Some(&owner),
                    None,
                    json!({"user_id":user.user_id,"access_level":level}),
                )
                .await,
            )
            .await;
        }
        let keys = format!("{base}/deploy_keys");
        let key = json!({
            "title": "CI deploy",
            "key": include_str!("../../../bigit-git/tests/public.pub"),
        });
        // Anonymous and non-members: hidden. Developer: forbidden.
        for method in ["GET", "POST"] {
            for (session, status) in [(None, 404), (Some(&outsider), 404), (Some(&developer), 403)]
            {
                assert_eq!(
                    request(&pool, method, &keys, session, None, key.clone())
                        .await
                        .status(),
                    status,
                    "{method}"
                );
            }
        }
        // A Maintainer without sudo may list but not add.
        assert_eq!(
            request(&pool, "GET", &keys, Some(&unelevated), None, Value::Null)
                .await
                .status(),
            200
        );
        assert_eq!(
            request(&pool, "POST", &keys, Some(&unelevated), None, key.clone())
                .await
                .status(),
            403
        );
        // Unknown fields and malformed keys are rejected.
        let mut extra = key.clone();
        extra["access_level"] = json!(50);
        assert!(
            request(&pool, "POST", &keys, Some(&maintainer), None, extra)
                .await
                .status()
                .is_client_error()
        );
        assert_eq!(
            request(
                &pool,
                "POST",
                &keys,
                Some(&maintainer),
                None,
                json!({"title":"x","key":"ssh-ed25519 AAAA"})
            )
            .await
            .status(),
            400
        );
        let created =
            body(request(&pool, "POST", &keys, Some(&maintainer), None, key.clone()).await).await;
        assert_eq!(created["can_push"], false);
        assert!(created["last_used_at"].is_null());
        // The same key cannot be added twice, nor as a user key.
        assert_eq!(
            request(&pool, "POST", &keys, Some(&maintainer), None, key.clone())
                .await
                .status(),
            409
        );
        let user_key = crate::authorization_tests::request(
            &pool,
            "POST",
            "/user/ssh_keys",
            Some(&maintainer),
            None,
            json!({"title":"mine","public_key":include_str!("../../../bigit-git/tests/public.pub")}),
        )
        .await;
        assert_eq!(user_key.status(), 409);
        let listed =
            body(request(&pool, "GET", &keys, Some(&maintainer), None, Value::Null).await).await;
        assert_eq!(listed.as_array().unwrap().len(), 1);
        let bot = sqlx::query!(
            r#"SELECT k.deploy_user_id AS "bot!",m.access_level,u.is_bot,u.username::text AS "username!"
            FROM ssh_keys k JOIN users u ON u.id=k.deploy_user_id
            JOIN members m ON m.user_id=u.id AND m.source_type='project' AND m.source_id=k.project_id
            WHERE k.id=$1"#,
            created["id"].as_i64().unwrap()
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(bot.is_bot);
        assert_eq!(bot.access_level, 20);
        // Read-only: the bot can fetch the project but not push to it.
        let id = project["id"].as_i64().unwrap();
        assert!(
            bigit_db::git::access(&pool, bot.bot, id, false)
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            bigit_db::git::access(&pool, bot.bot, id, true)
                .await
                .unwrap()
                .is_none()
        );
        let audit = sqlx::query_scalar!(
            "SELECT count(*) FROM audit_events WHERE action='deploy_key.create' AND entity_id=$1 AND actor_id=$2",
            id,
            maintainer.user_id
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(audit, Some(1));
        let one = format!("{keys}/{}", created["id"]);
        for (session, status) in [
            (None, 404),
            (Some(&outsider), 404),
            (Some(&developer), 403),
            (Some(&unelevated), 403),
        ] {
            assert_eq!(
                request(&pool, "DELETE", &one, session, None, Value::Null)
                    .await
                    .status(),
                status
            );
        }
        assert_eq!(
            request(&pool, "DELETE", &one, Some(&maintainer), None, Value::Null)
                .await
                .status(),
            204
        );
        assert_eq!(
            request(&pool, "DELETE", &one, Some(&maintainer), None, Value::Null)
                .await
                .status(),
            404
        );
        let state = sqlx::query_scalar!("SELECT state FROM users WHERE id=$1", bot.bot)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(state, "blocked");
        assert!(
            bigit_db::git::access(&pool, bot.bot, id, false)
                .await
                .unwrap()
                .is_none()
        );
        // Write keys get Developer access (protected refs stay closed in the push hook).
        let mut write = key.clone();
        write["can_push"] = json!(true);
        let created =
            body(request(&pool, "POST", &keys, Some(&maintainer), None, write).await).await;
        assert_eq!(created["can_push"], true);
        let bot = sqlx::query_scalar!(
            r#"SELECT deploy_user_id AS "bot!" FROM ssh_keys WHERE id=$1"#,
            created["id"].as_i64().unwrap()
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            bigit_db::git::access(&pool, bot, id, true)
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            bigit_db::deploy_keys::is_deploy_bot(&pool, bot)
                .await
                .unwrap()
        );
        // Expired keys are refused.
        let mut expired = key.clone();
        expired["expires_at"] = json!("2001-01-01T00:00:00Z");
        assert_eq!(
            request(&pool, "POST", &keys, Some(&maintainer), None, expired)
                .await
                .status(),
            400
        );
    }
}

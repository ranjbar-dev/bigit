//! Project credentials are managed by a project Owner using an elevated
//! browser session. A Git credential cannot administer itself.
use crate::identity::{Authenticated, Authorized, Sudo};
use axum::{
    Json, Router,
    extract::{FromRequestParts, OriginalUri, Path, Query},
    http::{HeaderMap, HeaderValue, StatusCode as Status, request::Parts},
    response::{IntoResponse, Response},
};
use bigit_core::policy::{self, Action, Actor, Resource};
use bigit_db::{
    namespaces::{self, Lookup},
    repository_tokens as db,
};
use bigit_server::contract::{self as api, CreateToken, IssuedToken, TokenInfo};
use secrecy::ExposeSecret;
use serde::Deserialize;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

type Result<T> = std::result::Result<T, Status>;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;
const BAD: Status = Status::BAD_REQUEST;
const HIDDEN: Status = Status::NOT_FOUND;
const SCOPES: [&str; 6] = [
    "read_repository",
    "write_repository",
    "read_registry",
    "write_registry",
    "read_package",
    "write_package",
];

pub fn register(mut router: Router) -> Router {
    router = api::access_tokens(router, list::<false>);
    router = api::deploy_tokens(router, list::<true>);
    router = api::create_access_token(router, issue::<false>);
    router = api::create_deploy_token(router, issue::<true>);
    router = api::revoke_access_token(router, revoke::<false>);
    api::revoke_deploy_token(router, revoke::<true>)
}
fn kind(deploy: bool) -> &'static str {
    if deploy { "deploy" } else { "project" }
}

#[derive(Deserialize)]
struct Selector {
    id: i64,
}
struct Owner {
    auth: Authorized<Sudo>,
    project: namespaces::Project,
    actor: i64,
}

async fn owned<R>(auth: &Authorized<R>, id: i64) -> Result<namespaces::Project> {
    let viewer = auth.principal()?.user_id;
    let project = namespaces::project(&auth.pool, viewer, Lookup::Id(id))
        .await
        .map_err(|_| ERROR)?
        .ok_or(HIDDEN)?;
    let actor = Actor::from_level(project.level);
    if !policy::can(actor, Action::ManageProject, Resource::Namespace) {
        return Err(
            if project.visibility == "private"
                && !policy::can(actor, Action::Read, Resource::Namespace)
            {
                HIDDEN
            } else {
                Status::FORBIDDEN
            },
        );
    }
    Ok(project)
}

impl<S: Send + Sync> FromRequestParts<S> for Owner {
    type Rejection = Status;
    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self> {
        let Path(Selector { id }) = Path::<Selector>::from_request_parts(parts, state)
            .await
            .map_err(|_| BAD)?;
        let auth = match Authorized::<Sudo>::from_request_parts(parts, state).await {
            Ok(auth) => auth,
            Err(Status::UNAUTHORIZED) => return Err(HIDDEN),
            Err(Status::FORBIDDEN) => {
                // A non-elevated outsider must also see a missing private project.
                let session = Authorized::<Authenticated>::from_request_parts(parts, state).await?;
                owned(&session, id).await?;
                return Err(Status::FORBIDDEN);
            }
            Err(error) => return Err(error),
        };
        let project = owned(&auth, id).await?;
        let actor = auth.principal()?.user_id;
        Ok(Self {
            auth,
            project,
            actor,
        })
    }
}

fn info(t: db::Token) -> TokenInfo {
    TokenInfo {
        id: t.id,
        name: t.name,
        token_prefix: t.token_prefix,
        scopes: t.scopes,
        expires_at: t.expires_at,
        last_used_at: t.last_used_at,
    }
}

#[derive(Deserialize)]
struct Page {
    cursor: Option<i64>,
    per_page: Option<i64>,
}

async fn list<const DEPLOY: bool>(
    o: Owner,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let cursor = page.cursor.unwrap_or(0);
    let size = page.per_page.unwrap_or(20);
    if cursor < 0 || !(1..=100).contains(&size) {
        return Err(BAD);
    }
    let mut rows = db::list(&o.auth.pool, o.project.id, kind(DEPLOY), cursor, size + 1)
        .await
        .map_err(|_| ERROR)?;
    let mut headers = HeaderMap::new();
    if rows.len() > size as usize {
        rows.pop();
        let next = rows.last().ok_or(ERROR)?.id;
        headers.insert("x-next-cursor", HeaderValue::from(next));
        headers.insert(
            "link",
            HeaderValue::from_str(&format!(
                "<{}?per_page={size}&cursor={next}>; rel=\"next\"",
                uri.0.path()
            ))
            .map_err(|_| BAD)?,
        );
    }
    Ok((
        headers,
        Json(rows.into_iter().map(info).collect::<Vec<_>>()),
    )
        .into_response())
}

async fn issue<const DEPLOY: bool>(
    o: Owner,
    Json(mut input): Json<CreateToken>,
) -> Result<Json<IssuedToken>> {
    o.auth
        .limit("repository-token", &o.actor.to_string())
        .await?;
    if o.project.archived {
        return Err(Status::FORBIDDEN);
    }
    if input.name.trim().is_empty()
        || input.name.chars().count() > 100
        || input.name.chars().any(char::is_control)
        || input.scopes.is_empty()
        || input.scopes.len() > SCOPES.len()
        || input.scopes.iter().any(|s| !SCOPES.contains(&s.as_str()))
    {
        return Err(BAD);
    }
    input.scopes.sort_unstable();
    input.scopes.dedup();
    let expiry = OffsetDateTime::parse(&input.expires_at, &Rfc3339)
        .map_err(|_| BAD)?
        .unix_timestamp();
    let now = OffsetDateTime::now_utc().unix_timestamp();
    if expiry <= now || expiry > now + 365 * 86400 {
        return Err(BAD);
    }
    let secret = crate::tokens::issue_secret(if DEPLOY { "bgd_" } else { "bgp_" })?;
    let raw = secret.expose_secret();
    let row = db::issue(
        &o.auth.pool,
        o.project.id,
        o.actor,
        db::Credential {
            kind: kind(DEPLOY),
            name: &input.name,
            prefix: &raw[..8],
            hash: &bigit_crypto::digest(raw),
            scopes: &input.scopes,
            expiry,
        },
    )
    .await
    .map_err(|_| ERROR)?
    .ok_or(BAD)?;
    Ok(Json(IssuedToken {
        token: raw.into(),
        info: info(row),
    }))
}

async fn revoke<const DEPLOY: bool>(
    o: Owner,
    Path((_, token_id)): Path<(i64, i64)>,
) -> Result<Status> {
    o.auth
        .limit("repository-token-revoke", &o.actor.to_string())
        .await?;
    if db::revoke(&o.auth.pool, o.project.id, o.actor, kind(DEPLOY), token_id)
        .await
        .map_err(|_| ERROR)?
    {
        Ok(Status::NO_CONTENT)
    } else {
        Err(HIDDEN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{authorization_tests::request, identity::tests::signed_in, refs::basic};
    use axum::body::to_bytes;
    use bigit_db::PgPool;
    use secrecy::SecretString;
    use serde_json::{Value, json};

    async fn ok(response: Response) -> Value {
        assert_eq!(response.status(), 200);
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap()
    }

    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn owner_sudo_and_project_isolation(pool: PgPool) {
        let owner = signed_in(&pool, false, true).await;
        let outsider = signed_in(&pool, false, true).await;
        let ordinary = signed_in(&pool, false, false).await;
        let maintainer = signed_in(&pool, false, true).await;
        let unelevated = signed_in(&pool, false, false).await;
        let mut ids = Vec::new();
        for path in ["source", "other"] {
            let group = namespaces::create_group(&pool, owner.user_id, None, path.into(), path)
                .await
                .unwrap();
            let p = namespaces::create_project(
                &pool,
                owner.user_id,
                group,
                "Code".into(),
                "code",
                "private".into(),
            )
            .await
            .unwrap();
            ids.push(p.id);
        }
        let id = ids[0];
        let other = ids[1];
        for (session, level) in [(&maintainer, 40), (&unelevated, 50)] {
            namespaces::add_member(&pool, owner.user_id, "project", id, session.user_id, level)
                .await
                .unwrap()
                .unwrap();
        }
        let expiry = (OffsetDateTime::now_utc() + time::Duration::days(2))
            .format(&Rfc3339)
            .unwrap();
        let body = json!({"name":"Sync","scopes":["read_repository"],"expires_at":expiry});
        for (endpoint, prefix) in [("access_tokens", "bgp_"), ("deploy_tokens", "bgd_")] {
            let path = format!("/projects/{id}/{endpoint}");
            let result =
                ok(request(&pool, "POST", &path, Some(&owner), None, body.clone()).await).await;
            let token = SecretString::from(result["token"].as_str().unwrap());
            let raw = token.expose_secret();
            assert!(raw.starts_with(prefix) && raw.len() == 55);
            assert_eq!(
                crc32fast::hash(&raw.as_bytes()[4..47]),
                u32::from_str_radix(&raw[47..], 16).unwrap()
            );
            let token_id = result["info"]["id"].as_i64().unwrap();
            let item = format!("{path}/{token_id}");
            for (method, url) in [("GET", &path), ("POST", &path), ("DELETE", &item)] {
                for (actor, expected) in [
                    (None, 404),
                    (Some(&outsider), 404),
                    (Some(&ordinary), 404),
                    (Some(&maintainer), 403),
                    (Some(&unelevated), 403),
                ] {
                    assert_eq!(
                        request(&pool, method, url, actor, None, body.clone())
                            .await
                            .status()
                            .as_u16(),
                        expected,
                        "{method} {url}"
                    );
                }
            }
            let list =
                ok(request(&pool, "GET", &path, Some(&owner), None, Value::Null).await).await;
            assert_eq!(list[0]["token_prefix"], &raw[..8]);
            assert!(!list.to_string().contains(raw));
            let bot = basic(&pool, "sync", token.clone(), "127.0.0.1", false, id)
                .await
                .unwrap();
            assert!(
                basic(&pool, "sync", token.clone(), "127.0.0.1", true, id)
                    .await
                    .is_err()
            );
            assert!(
                basic(&pool, "sync", token.clone(), "127.0.0.1", false, other)
                    .await
                    .is_err()
            );
            assert_eq!(
                request(
                    &pool,
                    "DELETE",
                    &format!("/projects/{other}/{endpoint}/{token_id}"),
                    Some(&owner),
                    None,
                    Value::Null
                )
                .await
                .status(),
                404
            );
            for method in ["PATCH", "DELETE"] {
                assert_eq!(
                    request(
                        &pool,
                        method,
                        &format!("/projects/{id}/members/{bot}"),
                        Some(&owner),
                        None,
                        json!({"access_level":50})
                    )
                    .await
                    .status(),
                    404
                );
            }
            assert!(
                bigit_db::git::access(&pool, bot, id, true)
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                request(&pool, "DELETE", &item, Some(&owner), None, Value::Null)
                    .await
                    .status(),
                204
            );
            assert!(
                basic(&pool, "sync", token, "127.0.0.1", false, id)
                    .await
                    .is_err()
            );
            assert!(
                bigit_db::git::access(&pool, bot, id, false)
                    .await
                    .unwrap()
                    .is_none()
            );
            for invalid in [
                json!({"name":"","scopes":["read_repository"],"expires_at":expiry}),
                json!({"name":"Bad","scopes":["api"],"expires_at":expiry}),
                json!({"name":"Bad","scopes":["write_repository"],"expires_at":"2001-01-01T00:00:00Z"}),
            ] {
                assert_eq!(
                    request(&pool, "POST", &path, Some(&owner), None, invalid)
                        .await
                        .status(),
                    400
                );
            }
        }
    }
}

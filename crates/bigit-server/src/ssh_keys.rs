//! User-owned SSH and OpenPGP keys. Authorization runs before any key parser.
use crate::identity::{Authenticated, Authorized, Sudo};
use axum::{
    Json, Router,
    extract::{OriginalUri, Path, Query},
    http::{HeaderMap, HeaderValue, StatusCode as Status},
    response::{IntoResponse, Response},
};
use bigit_db::keys::{self, Kind};
use bigit_git::{KeyError, parse_gpg, parse_ssh};
use bigit_server::contract::{self as api, AddGpgKey, AddSshKey, GpgKey, SshKey};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

const BAD: Status = Status::BAD_REQUEST;
const INTERNAL: Status = Status::INTERNAL_SERVER_ERROR;
type Result<T> = std::result::Result<T, Status>;
static PARSERS: Semaphore = Semaphore::const_new(4);
mod deploy;

pub fn register(mut app: Router) -> Router {
    app = api::ssh_keys(app, ssh_keys);
    app = api::create_ssh_keys(app, create_ssh);
    app = api::delete_ssh_keys(app, delete_ssh);
    app = deploy::register(app);
    app = api::gpg_keys(app, gpg_keys);
    app = api::create_gpg_keys(app, create_gpg);
    api::delete_gpg_keys(app, delete_gpg)
}

async fn parse<T: Send + 'static>(
    f: impl FnOnce() -> std::result::Result<T, KeyError> + Send + 'static,
) -> Result<T> {
    let permit = PARSERS
        .try_acquire()
        .map_err(|_| Status::TOO_MANY_REQUESTS)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        f()
    })
    .await
    // A panicking parser means the input was malformed.
    .map_err(|_| BAD)?
    .map_err(|e| match e {
        KeyError::Invalid => BAD,
        KeyError::Unavailable => Status::SERVICE_UNAVAILABLE,
    })
}

fn ssh_json(key: keys::SshKey) -> SshKey {
    SshKey {
        id: key.id,
        title: key.title,
        key_type: key.key_type,
        public_key: key.public_key,
        fingerprint_sha256: key.fingerprint_sha256,
        expires_at: key.expires_at,
    }
}
fn gpg_json(key: keys::GpgKey) -> GpgKey {
    GpgKey {
        id: key.id,
        key_id: key.key_id,
        public_key: key.public_key,
        fingerprint: key.fingerprint,
        emails: key.emails,
    }
}

async fn create_ssh(auth: Authorized<Sudo>, Json(input): Json<AddSshKey>) -> Result<Json<SshKey>> {
    let user = auth.principal()?.user_id;
    auth.limit("keys", &user.to_string()).await?;
    let key =
        parse(move || parse_ssh(&input.title, &input.public_key, input.expires_at.as_deref()))
            .await?;
    let saved = keys::add_ssh(
        &auth.pool,
        user,
        &key.title,
        &key.key_type,
        &key.public_key,
        &key.fingerprint,
        key.expiry,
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
    Ok(Json(ssh_json(saved)))
}
async fn create_gpg(auth: Authorized<Sudo>, Json(input): Json<AddGpgKey>) -> Result<Json<GpgKey>> {
    let user = auth.principal()?.user_id;
    auth.limit("keys", &user.to_string()).await?;
    let key = parse(move || parse_gpg(&input.public_key)).await?;
    let saved = keys::add_gpg(
        &auth.pool,
        user,
        &key.key_id,
        &key.fingerprint,
        &key.public_key,
        &key.emails,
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
    Ok(Json(gpg_json(saved)))
}

#[derive(Deserialize)]
struct Page {
    cursor: Option<i64>,
    per_page: Option<i64>,
}
impl Page {
    fn bounds(&self) -> Result<(i64, i64)> {
        let after = self.cursor.unwrap_or(0);
        let count = self.per_page.unwrap_or(20);
        if after < 0 || !(1..=100).contains(&count) {
            return Err(BAD);
        }
        Ok((after, count + 1))
    }
    fn send<T: Serialize>(
        self,
        mut rows: Vec<T>,
        uri: OriginalUri,
        id: impl FnOnce(&T) -> i64,
    ) -> Result<Response> {
        let n = self.per_page.unwrap_or(20) as usize;
        let mut headers = HeaderMap::new();
        if rows.len() > n {
            rows.truncate(n);
            let cursor = id(rows.last().ok_or(INTERNAL)?);
            headers.insert("x-next-cursor", HeaderValue::from(cursor));
            headers.insert(
                "link",
                HeaderValue::from_str(&format!(
                    "<{}?cursor={cursor}&per_page={n}>; rel=\"next\"",
                    uri.0.path()
                ))
                .map_err(|_| INTERNAL)?,
            );
        }
        Ok((headers, Json(rows)).into_response())
    }
}
async fn ssh_keys(
    auth: Authorized<Authenticated>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let (cursor, count) = page.bounds()?;
    let rows = keys::ssh_keys(&auth.pool, auth.principal()?.user_id, cursor, count)
        .await
        .map_err(|_| INTERNAL)?;
    page.send(rows.into_iter().map(ssh_json).collect(), uri, |k| k.id)
}
async fn gpg_keys(
    auth: Authorized<Authenticated>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let (cursor, count) = page.bounds()?;
    let rows = keys::gpg_keys(&auth.pool, auth.principal()?.user_id, cursor, count)
        .await
        .map_err(|_| INTERNAL)?;
    page.send(rows.into_iter().map(gpg_json).collect(), uri, |k| k.id)
}
async fn remove(auth: Authorized<Sudo>, id: i64, kind: Kind) -> Result<Status> {
    let user = auth.principal()?.user_id;
    auth.limit("keys", &user.to_string()).await?;
    let removed = keys::remove(&auth.pool, user, id, kind)
        .await
        .map_err(|_| INTERNAL)?;
    if !removed {
        return Err(Status::NOT_FOUND);
    }
    Ok(Status::NO_CONTENT)
}
async fn delete_ssh(auth: Authorized<Sudo>, Path(id): Path<i64>) -> Result<Status> {
    remove(auth, id, Kind::Ssh).await
}
async fn delete_gpg(auth: Authorized<Sudo>, Path(id): Path<i64>) -> Result<Status> {
    remove(auth, id, Kind::Gpg).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::tests::{TestSession, signed_in};
    use axum::{
        Extension,
        body::{Body, to_bytes},
        http::Request,
    };
    use bigit_db::PgPool;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    async fn request(
        pool: &PgPool,
        method: &str,
        path: &str,
        user: Option<&TestSession>,
        data: &Value,
    ) -> Response {
        let mut req = Request::builder()
            .method(method)
            .uri(format!("/api/v1/user/{path}"))
            .header("origin", bigit_mail::origin())
            .header("content-type", "application/json");
        if let Some(user) = user {
            req = req
                .header("cookie", &user.cookie)
                .header("x-csrf-token", &user.csrf);
        }
        register(Router::new())
            .layer(Extension(pool.clone()))
            .oneshot(req.body(Body::from(data.to_string())).unwrap())
            .await
            .unwrap()
    }
    async fn success(response: Response) -> Value {
        assert_eq!(response.status(), Status::OK);
        serde_json::from_slice(&to_bytes(response.into_body(), 256 * 1024).await.unwrap()).unwrap()
    }
    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn isolated_keyrings(pool: PgPool) {
        let owner = signed_in(&pool, false, true).await;
        let outsider = signed_in(&pool, false, true).await;
        let ordinary = signed_in(&pool, false, false).await;
        let gpg = json!({"public_key":include_str!("../../bigit-git/tests/public.asc")});
        let ssh =
            json!({"title":"Laptop","public_key":include_str!("../../bigit-git/tests/public.pub")});
        // A valid signature on an unverified identity is insufficient.
        assert_eq!(
            request(&pool, "POST", "gpg_keys", Some(&owner), &gpg)
                .await
                .status(),
            BAD
        );
        sqlx::query!("INSERT INTO user_emails(user_id,email,verified_at) VALUES($1,'key@example.test',now())",owner.user_id)
            .execute(&pool).await.unwrap();
        for (kind, input) in [("ssh_keys", ssh), ("gpg_keys", gpg)] {
            for method in ["GET", "POST"] {
                assert_eq!(
                    request(&pool, method, kind, None, &input).await.status(),
                    Status::UNAUTHORIZED
                );
            }
            assert_eq!(
                request(&pool, "POST", kind, Some(&ordinary), &input)
                    .await
                    .status(),
                Status::FORBIDDEN
            );
            let row = success(request(&pool, "POST", kind, Some(&owner), &input).await).await;
            let path = format!("{kind}/{}", row["id"]);
            let rows = success(request(&pool, "GET", kind, Some(&owner), &Value::Null).await).await;
            assert_eq!(rows, json!([row]));
            for other in [&ordinary, &outsider] {
                assert_eq!(
                    success(request(&pool, "GET", kind, Some(other), &Value::Null).await).await,
                    json!([])
                );
            }
            for (who, status) in [
                (None, 401),
                (Some(&ordinary), 403),
                (Some(&outsider), 404),
                (Some(&owner), 204),
                (Some(&owner), 404),
            ] {
                assert_eq!(
                    request(&pool, "DELETE", &path, who, &Value::Null)
                        .await
                        .status(),
                    status
                );
            }
        }
        let events=sqlx::query!("SELECT action FROM audit_events WHERE actor_id=$1 AND entity_type IN ('ssh_key','gpg_key') ORDER BY id LIMIT 5",owner.user_id).fetch_all(&pool).await.unwrap();
        assert_eq!(
            events.iter().map(|e| e.action.as_str()).collect::<Vec<_>>(),
            [
                "ssh_key.create",
                "ssh_key.delete",
                "gpg_key.create",
                "gpg_key.delete"
            ]
        );
    }
}

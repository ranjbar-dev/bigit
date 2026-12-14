use crate::identity::{Authenticated, Authorized, Sudo};
use axum::{
    Json, Router,
    extract::{Path, Query},
    http::{HeaderMap, HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use bigit_crypto::digest;
use bigit_db::{PgPool, tokens as db};
use bigit_server::contract::{self as api, CreateToken, IssuedToken, TokenInfo};
use secrecy::{ExposeSecret, SecretString};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const BAD: Status = Status::BAD_REQUEST;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;
type Result<T> = std::result::Result<T, Status>;
const SCOPES: [&str; 8] = [
    "api",
    "read_api",
    "read_repository",
    "write_repository",
    "read_registry",
    "write_registry",
    "read_package",
    "write_package",
];

pub fn register(router: Router) -> Router {
    let router = api::tokens(router, list);
    let router = api::create_tokens(router, issue);
    api::delete_tokens(router, revoke)
}

pub(crate) fn issue_secret(prefix: &str) -> Result<SecretString> {
    bigit_crypto::prefixed_token(prefix).map_err(|_| ERROR)
}

/// The personal access token a request presents to the REST API, if any:
/// `Authorization: Bearer <token>` or GitLab's `PRIVATE-TOKEN: <token>` (docs/API.md
/// "Conventions"). Only consulted when the request has no session cookie.
pub(crate) fn presented(headers: &HeaderMap) -> Option<&str> {
    if let Some(v) = headers.get(header::AUTHORIZATION) {
        return Some(
            v.to_str()
                .ok()
                .and_then(|v| v.strip_prefix("Bearer "))
                .unwrap_or_default(),
        );
    }
    headers
        .get("private-token")
        .map(|v| v.to_str().unwrap_or_default())
}

/// The scope a REST request needs (SECURITY.md §2 "Tokens"): `read_api` or `api` for safe
/// methods, `api` for everything else. Tokens with only Git, registry or package scopes
/// get 403 here; unknown, malformed, expired and revoked tokens, tokens of blocked users
/// and of users whose forced 2FA enrollment is due get 401.
pub enum RequireScope {
    ReadApi,
    Api,
}
impl RequireScope {
    pub async fn resolve(&self, pool: &PgPool, raw: &str) -> Result<i64> {
        if !raw.starts_with("bgt_") || raw.len() != 55 || !raw.is_ascii() {
            return Err(Status::UNAUTHORIZED);
        }
        let principal = db::resolve(pool, &digest(raw))
            .await
            .map_err(|_| ERROR)?
            .ok_or(Status::UNAUTHORIZED)?;
        if !self.allows(&principal.scopes) {
            return Err(Status::FORBIDDEN);
        }
        Ok(principal.user_id)
    }
    fn allows(&self, scopes: &[String]) -> bool {
        scopes
            .iter()
            .any(|s| s == "api" || (s == "read_api" && matches!(self, Self::ReadApi)))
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

#[derive(serde::Deserialize)]
struct Page {
    cursor: Option<i64>,
    per_page: Option<i64>,
}
async fn list(auth: Authorized<Authenticated>, Query(page): Query<Page>) -> Result<Response> {
    let size = page.per_page.unwrap_or(20);
    let after = page.cursor.unwrap_or(0);
    if !(1..=100).contains(&size) || after < 0 {
        return Err(BAD);
    }
    let mut tokens = db::list(&auth.pool, auth.principal()?.user_id, after, size + 1)
        .await
        .map_err(|_| ERROR)?;
    let mut headers = HeaderMap::new();
    if tokens.len() > size as usize {
        tokens.pop();
        let cursor = tokens.last().ok_or(ERROR)?.id;
        headers.insert("x-next-cursor", HeaderValue::from(cursor));
        headers.insert(
            header::LINK,
            HeaderValue::from_str(&format!(
                "</api/v1/user/tokens?cursor={cursor}&per_page={size}>; rel=\"next\""
            ))
            .map_err(|_| ERROR)?,
        );
    }
    Ok((
        headers,
        Json(tokens.into_iter().map(info).collect::<Vec<_>>()),
    )
        .into_response())
}
async fn issue(
    auth: Authorized<Sudo>,
    Json(mut input): Json<CreateToken>,
) -> Result<Json<IssuedToken>> {
    let id = auth.principal()?.user_id;
    auth.limit("tokens", &id.to_string()).await?;
    if input.name.trim().is_empty()
        || input.name.len() > 128
        || input.name.chars().any(char::is_control)
        || input.scopes.is_empty()
        || input.scopes.len() > SCOPES.len()
        || input.scopes.iter().any(|s| !SCOPES.contains(&s.as_str()))
    {
        return Err(BAD);
    }
    input.scopes.sort_unstable();
    input.scopes.dedup();
    let expires = OffsetDateTime::parse(&input.expires_at, &Rfc3339)
        .map_err(|_| BAD)?
        .unix_timestamp();
    let token = issue_secret("bgt_")?;
    let raw = token.expose_secret();
    let row = db::issue(
        &auth.pool,
        id,
        &input.name,
        &input.scopes,
        expires,
        &raw[..8],
        &digest(raw),
    )
    .await
    .map_err(|_| ERROR)?
    .ok_or(BAD)?;
    Ok(Json(IssuedToken {
        info: info(row),
        token: raw.to_owned(),
    }))
}
async fn revoke(auth: Authorized<Sudo>, Path(id): Path<i64>) -> Result<Status> {
    let user = auth.principal()?.user_id;
    auth.limit("tokens", &user.to_string()).await?;
    if !db::revoke(&auth.pool, user, id).await.map_err(|_| ERROR)? {
        return Err(Status::NOT_FOUND);
    }
    Ok(Status::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scopes_per_method() {
        let has = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for scope in SCOPES {
            let scopes = has(&[scope]);
            assert_eq!(
                RequireScope::ReadApi.allows(&scopes),
                matches!(scope, "api" | "read_api")
            );
            assert_eq!(RequireScope::Api.allows(&scopes), scope == "api");
        }
        assert!(!RequireScope::ReadApi.allows(&[]));
    }
    #[test]
    fn presented_credentials() {
        let mut h = HeaderMap::new();
        assert_eq!(presented(&h), None);
        h.insert("private-token", HeaderValue::from_static("bgt_x"));
        assert_eq!(presented(&h), Some("bgt_x"));
        // Authorization wins, and a non-Bearer scheme is an empty (invalid) credential.
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Basic eDp5"),
        );
        assert_eq!(presented(&h), Some(""));
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer bgt_y"),
        );
        assert_eq!(presented(&h), Some("bgt_y"));
    }
    #[test]
    fn encoded_secret() {
        let token = issue_secret("bgt_").unwrap();
        let bytes = token.expose_secret().as_bytes();
        assert_eq!(bytes.len(), 55);
        assert!(bytes[4..47].iter().all(u8::is_ascii_alphanumeric));
        assert_eq!(
            &bytes[47..],
            format!("{:08x}", crc32fast::hash(&bytes[4..47])).as_bytes()
        );
    }
}

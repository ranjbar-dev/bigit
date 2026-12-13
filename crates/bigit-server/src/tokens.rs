use crate::identity::{Authenticated, Authorized, Sudo};
use axum::{
    Json, Router,
    extract::{Path, Query},
    http::{HeaderMap, HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use bigit_crypto::{digest, token};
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
    if !matches!(
        prefix,
        "bgt_" | "bgp_" | "bgd_" | "bgj_" | "bgr_" | "bgrt_" | "bgtt_"
    ) {
        return Err(ERROR);
    }
    const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut bytes = digest(token().map_err(|_| ERROR)?.expose_secret());
    let mut chars = [0u8; 43];
    for digit in chars.iter_mut().rev() {
        let mut carry = 0u16;
        for byte in &mut bytes {
            let current = (carry << 8) | u16::from(*byte);
            *byte = (current / 62) as u8;
            carry = current % 62;
        }
        *digit = ALPHABET[carry as usize];
    }
    let payload = std::str::from_utf8(&chars).map_err(|_| ERROR)?;
    Ok(format!("{prefix}{payload}{:08x}", crc32fast::hash(&chars)).into())
}

pub enum RequireScope {
    ReadApi,
    Api,
}
impl RequireScope {
    pub async fn bearer(&self, pool: &PgPool, headers: &HeaderMap) -> Result<i64> {
        let raw = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(Status::UNAUTHORIZED)?;
        if !raw.starts_with("bgt_") || raw.len() != 55 || !raw.is_ascii() {
            return Err(Status::UNAUTHORIZED);
        }
        let principal = db::resolve(pool, &digest(raw))
            .await
            .map_err(|_| ERROR)?
            .ok_or(Status::UNAUTHORIZED)?;
        if !principal
            .scopes
            .iter()
            .any(|s| s == "api" || (s == "read_api" && matches!(self, Self::ReadApi)))
        {
            return Err(Status::FORBIDDEN);
        }
        Ok(principal.user_id)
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

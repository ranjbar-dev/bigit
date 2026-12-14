//! Docker token authentication (`GET /-/registry/token`) and the JWKS of its keys.
//!
//! Clients present Basic credentials (a personal access token with `read_registry` or
//! `write_registry`, a deploy or project token, `CI_JOB_TOKEN` as `gitlab-ci-token`, or a
//! password when the account has no second factor) and receive an ES256 JWT whose
//! `access` claim is the requested scopes intersected with what the principal may do:
//! Reporter+ pull, Developer+ push, Maintainer+ delete. Anonymous pulls are not allowed.
use super::Registry;
use axum::{
    Extension, Json, Router,
    extract::Request,
    http::{HeaderMap, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use bigit_crypto::{digest, verify_password};
use bigit_db::{PgPool, git as gitdb, identity, registry as db};
use bigit_registry::{
    name,
    token::{self as jwt, Access, Action, Audience, Claims, Principal, Scope},
};
use bigit_server::registry_api::{self as contract, RegistryToken};
use secrecy::{ExposeSecret, SecretString};
use std::collections::BTreeSet;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub(crate) fn register(app: Router) -> Router {
    let app = contract::registry_token(app, issue);
    contract::registry_jwks(app, jwks)
}

/// Tokens issued per principal and 15 minutes (each `docker pull` asks once per image).
const ISSUE_LIMIT: identity::Limit = identity::Limit {
    max: 1200,
    window_seconds: 900,
};

/// Who asked, and what they may do in general.
#[derive(Debug, Clone)]
pub(crate) enum Who {
    /// A user signed in with a password or a personal access token.
    User {
        id: i64,
        username: String,
        /// Token scopes permit push (and delete with the role).
        write: bool,
    },
    /// A deploy or project token, or `CI_JOB_TOKEN`: one project only.
    Project {
        user: i64,
        username: String,
        kind: String,
        project: i64,
        read: bool,
        write: bool,
        job: Option<i64>,
    },
}

fn challenge() -> Response {
    (
        Status::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Basic realm=\"BiGit Registry\"")],
    )
        .into_response()
}

fn basic(headers: &HeaderMap) -> Option<(String, SecretString)> {
    let mut all = headers.get_all(header::AUTHORIZATION).iter();
    let value = all.next()?;
    if all.next().is_some() {
        return None;
    }
    let (scheme, encoded) = value.to_str().ok()?.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("Basic") || encoded.len() > 1024 {
        return None;
    }
    let decoded = String::from_utf8(STANDARD.decode(encoded.trim()).ok()?).ok()?;
    let (login, password) = decoded.split_once(':')?;
    Some((login.to_owned(), password.into()))
}

fn throttle_key(ip: &str, identifier: &str) -> String {
    format!(
        "{:x?}",
        digest(&format!(
            "registry|{ip}|{}",
            identifier.to_ascii_lowercase()
        ))
    )
}

async fn limited(pool: &PgPool, key: &str) -> Result<bool, Status> {
    Ok(!identity::throttle(pool, key, identity::Limit::STRICT)
        .await
        .map_err(|_| Status::INTERNAL_SERVER_ERROR)?
        .allowed)
}

/// Authenticate Basic credentials. Failures count against a strict per-IP bucket.
pub(crate) async fn authenticate(
    pool: &PgPool,
    login: &str,
    password: SecretString,
    ip: &str,
) -> Result<Who, Status> {
    let secret = password.expose_secret();
    if login.is_empty() || login.len() > 254 || secret.is_empty() || secret.len() > 512 {
        return Err(Status::UNAUTHORIZED);
    }
    let token_kind = ["bgt_", "bgp_", "bgd_", "bgj_"]
        .into_iter()
        .find(|p| secret.starts_with(p));
    if let Some(prefix) = token_kind {
        let hash = digest(secret);
        let who = if prefix == "bgt_" {
            match bigit_db::tokens::resolve(pool, &hash)
                .await
                .map_err(|_| Status::INTERNAL_SERVER_ERROR)?
            {
                Some(p) => {
                    let has = |s: &str| p.scopes.iter().any(|x| x == s);
                    let write = has("write_registry") || has("api");
                    let read = write || has("read_registry");
                    match (read, db::active_user(pool, p.user_id).await) {
                        (true, Ok(Some(username))) => Some(Who::User {
                            id: p.user_id,
                            username,
                            write,
                        }),
                        (_, Err(_)) => return Err(Status::INTERNAL_SERVER_ERROR),
                        _ => None,
                    }
                }
                None => None,
            }
        } else {
            match db::project_credential(pool, &hash)
                .await
                .map_err(|_| Status::INTERNAL_SERVER_ERROR)?
            {
                // CI_JOB_TOKEN is only accepted with the conventional user name.
                Some(c) if (c.kind == "job") == (login == "gitlab-ci-token") => {
                    let username = db::active_user(pool, c.user_id)
                        .await
                        .map_err(|_| Status::INTERNAL_SERVER_ERROR)?;
                    let has = |s: &str| c.scopes.iter().any(|x| x == s);
                    username.map(|username| Who::Project {
                        user: c.user_id,
                        username,
                        read: has("read_registry") || has("write_registry"),
                        write: has("write_registry"),
                        kind: c.kind,
                        project: c.project_id,
                        job: c.job_id,
                    })
                }
                _ => None,
            }
        };
        if let Some(who) = who {
            return Ok(who);
        }
        if limited(pool, &throttle_key(ip, "invalid-token")).await? {
            return Err(Status::TOO_MANY_REQUESTS);
        }
        return Err(Status::UNAUTHORIZED);
    }
    if limited(pool, &throttle_key(ip, login)).await? {
        return Err(Status::TOO_MANY_REQUESTS);
    }
    let row = identity::credentials(pool, login)
        .await
        .map_err(|_| Status::INTERNAL_SERVER_ERROR)?;
    let hash = row
        .as_ref()
        .and_then(|r| r.password_hash.as_deref())
        .map(SecretString::from);
    let check = verify_password(password, hash)
        .await
        .map_err(|_| Status::SERVICE_UNAVAILABLE)?;
    if let Some(r) = row.as_ref().filter(|r| r.active && check.valid) {
        // Accounts with a second factor must use a token (SECURITY.md §2).
        if !r.totp_enabled
            && !r.has_passkey
            && let Some(stored) = r.password_hash.as_deref()
            && gitdb::password_allowed(pool, r.id, stored)
                .await
                .map_err(|_| Status::INTERNAL_SERVER_ERROR)?
            && let Some(username) = db::active_user(pool, r.id)
                .await
                .map_err(|_| Status::INTERNAL_SERVER_ERROR)?
        {
            return Ok(Who::User {
                id: r.id,
                username,
                write: true,
            });
        }
    } else {
        identity::failed(pool, row.map(|r| r.id))
            .await
            .map_err(|_| Status::INTERNAL_SERVER_ERROR)?;
    }
    Err(Status::UNAUTHORIZED)
}

/// The actions of `wanted` that `who` may perform on the project `target`.
pub(crate) fn permitted(
    who: &Who,
    target: &db::Target,
    wanted: &BTreeSet<Action>,
) -> BTreeSet<Action> {
    let level = target.level;
    let readable = level >= 20 || target.visibility == "internal";
    let mut out = BTreeSet::new();
    if !target.registry_enabled {
        return out;
    }
    for action in wanted {
        let ok = match who {
            Who::User { write, .. } => match action {
                Action::Pull => readable,
                Action::Push => *write && level >= 30 && !target.archived,
                Action::Delete => *write && level >= 40 && !target.archived,
            },
            Who::Project {
                kind,
                project,
                read,
                write,
                ..
            } => {
                if *project != target.id {
                    false
                } else if kind == "deploy" {
                    // Deploy tokens carry no role: their scopes decide (GitLab semantics).
                    match action {
                        Action::Pull => *read,
                        Action::Push => *write && !target.archived,
                        Action::Delete => false,
                    }
                } else {
                    match action {
                        Action::Pull => *read && readable,
                        Action::Push => *write && level >= 30 && !target.archived,
                        Action::Delete => {
                            kind == "project" && *write && level >= 40 && !target.archived
                        }
                    }
                }
            }
        };
        if ok {
            out.insert(*action);
        }
    }
    out
}

fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

/// Sign a token for `access` (also used for the scanner's pull token).
pub(crate) fn sign(
    registry: &Registry,
    subject: &str,
    access: Vec<Access>,
    principal: Principal,
    lifetime: i64,
) -> Result<(String, i64), Status> {
    let issued = now();
    let claims = Claims {
        iss: registry.issuer_name.clone(),
        sub: subject.to_owned(),
        aud: Audience::One(registry.service.clone()),
        exp: issued + lifetime,
        nbf: issued - 5,
        iat: issued,
        jti: uuid::Uuid::new_v4().simple().to_string(),
        access,
        bigit: principal,
    };
    let token = registry
        .issuer
        .sign(&claims)
        .map_err(|_| Status::INTERNAL_SERVER_ERROR)?;
    Ok((token, issued))
}

fn query_values<'a>(query: &'a str, key: &str) -> impl Iterator<Item = String> + 'a {
    let key = key.to_owned();
    query.split('&').filter_map(move |pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (k == key).then(|| decode(v)).flatten()
    })
}

fn decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

async fn issue(
    registry: Option<Extension<Registry>>,
    Extension(pool): Extension<PgPool>,
    request: Request,
) -> Response {
    let Some(Extension(registry)) = registry else {
        return Status::NOT_FOUND.into_response();
    };
    let (parts, _) = request.into_parts();
    let query = parts.uri.query().unwrap_or_default();
    if query.len() > 8192 {
        return Status::BAD_REQUEST.into_response();
    }
    let mut services = query_values(query, "service");
    match (services.next(), services.next()) {
        (Some(s), None) if s == registry.service => {}
        _ => return Status::BAD_REQUEST.into_response(),
    }
    let raw: Vec<String> = query_values(query, "scope").collect();
    let Ok(scopes) = jwt::parse_scopes(raw.iter().map(String::as_str)) else {
        return Status::BAD_REQUEST.into_response();
    };
    let Some((login, password)) = basic(&parts.headers) else {
        return challenge();
    };
    let ip = crate::identity::client_ip(&parts).to_string();
    let who = match authenticate(&pool, &login, password, &ip).await {
        Ok(w) => w,
        Err(Status::UNAUTHORIZED) => return challenge(),
        Err(s) => return s.into_response(),
    };
    let (user, subject, job) = match &who {
        Who::User { id, username, .. } => (*id, username.clone(), None),
        Who::Project {
            user,
            username,
            job,
            ..
        } => (*user, username.clone(), *job),
    };
    let bucket = format!("{:x?}", digest(&format!("registry-token|user|{user}")));
    match identity::throttle(&pool, &bucket, ISSUE_LIMIT).await {
        Ok(w) if w.allowed => {}
        Ok(_) => return Status::TOO_MANY_REQUESTS.into_response(),
        Err(_) => return Status::INTERNAL_SERVER_ERROR.into_response(),
    }
    let access = match grant(&pool, &who, user, &scopes).await {
        Ok(a) => a,
        Err(s) => return s.into_response(),
    };
    let principal = Principal {
        user_id: Some(user),
        job_id: job,
        scanner: false,
    };
    let (token, issued) = match sign(&registry, &subject, access, principal, jwt::TOKEN_SECONDS) {
        Ok(t) => t,
        Err(s) => return s.into_response(),
    };
    let issued_at = OffsetDateTime::from_unix_timestamp(issued)
        .ok()
        .and_then(|t| t.format(&Rfc3339).ok())
        .unwrap_or_default();
    tracing::info!(user, scopes = scopes.len(), "registry token issued");
    Json(RegistryToken {
        access_token: token.clone(),
        token,
        expires_in: jwt::TOKEN_SECONDS,
        issued_at,
    })
    .into_response()
}

/// Intersect the requested scopes with what `who` may do.
async fn grant(
    pool: &PgPool,
    who: &Who,
    user: i64,
    scopes: &[Scope],
) -> Result<Vec<Access>, Status> {
    let mut access = Vec::new();
    for scope in scopes {
        if !name::valid(&scope.name) {
            continue;
        }
        let candidates: Vec<String> = name::candidates(&scope.name)
            .into_iter()
            .map(|(p, _)| p.to_owned())
            .collect();
        let Some(target) = db::resolve(pool, &candidates, user)
            .await
            .map_err(|_| Status::INTERNAL_SERVER_ERROR)?
        else {
            continue;
        };
        let actions = permitted(who, &target, &scope.actions);
        if !actions.is_empty() {
            access.push(Access::repository(&scope.name, target.id, &actions));
        }
    }
    Ok(access)
}

async fn jwks(registry: Option<Extension<Registry>>) -> Response {
    match registry {
        Some(Extension(r)) => Json(r.verifier.jwks()).into_response(),
        None => Status::NOT_FOUND.into_response(),
    }
}

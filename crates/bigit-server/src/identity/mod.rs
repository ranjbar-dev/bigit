use axum::{
    Json, Router,
    extract::{ConnectInfo, FromRequestParts, Path, Query},
    http::{HeaderMap, HeaderValue, Method, StatusCode as Status, header, request::Parts},
    response::{IntoResponse, Response},
};
use bigit_core::policy::{self, IdentityAccess};
use bigit_crypto::{self as crypto, MasterKey, digest, matches_hash};
use bigit_db::{PgPool, identity as db};
use bigit_server::contract::{self as api, AuthState, User};
use secrecy::{ExposeSecret, SecretString};
use std::{marker::PhantomData, net::SocketAddr};
use tokio::sync::OnceCell;

type ApiResult<T> = Result<T, Status>;
mod factors;
mod passkeys;
mod profile;

pub fn register(mut router: Router) -> Router {
    router = factors::register(router);
    router = passkeys::register(router);
    router = profile::register(router);
    router = api::login(router, login);
    router = api::logout(router, logout);
    router = api::current_user(router, current);
    router = api::csrf(router, csrf);
    router = api::invite(router, invite);
    router = api::impersonate(router, impersonate);
    router = api::accept_invite(router, accept);
    router = api::forgot_password(router, forgot_password);
    router = api::reset_password(router, reset_password);
    router = api::totp_setup(router, setup);
    router = api::totp_enable(router, enable);
    router = api::totp_verify(router, verify);
    router = api::recovery_verify(router, recover);
    router = api::sudo(router, sudo);
    router = api::sessions(router, sessions);
    api::revoke_session(router, revoke)
}

const SESSION: &str = "__Host-bigit_session";
const CSRF: &str = "__Host-bigit_csrf";

fn internal<E>(_: E) -> Status {
    Status::INTERNAL_SERVER_ERROR
}

fn crypto_error(error: crypto::Error) -> Status {
    match error {
        crypto::Error::Password => Status::BAD_REQUEST,
        crypto::Error::Busy => Status::TOO_MANY_REQUESTS,
        crypto::Error::Crypto => Status::INTERNAL_SERVER_ERROR,
    }
}

static KEY: OnceCell<MasterKey> = OnceCell::const_new();

pub(crate) async fn master() -> ApiResult<&'static MasterKey> {
    KEY.get_or_try_init(MasterKey::load)
        .await
        .map_err(crypto_error)
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> ApiResult<Option<&'a str>> {
    let mut found = None;
    for value in headers.get_all(header::COOKIE) {
        for segment in value.to_str().map_err(|_| Status::BAD_REQUEST)?.split(';') {
            if let Some((key, value)) = segment.trim().split_once('=')
                && key == name
            {
                if found.is_some() || value.len() != 43 {
                    return Err(Status::BAD_REQUEST);
                }
                found = Some(value);
            }
        }
    }
    Ok(found)
}

fn check_csrf(headers: &HeaderMap, principal: &db::Principal) -> ApiResult<()> {
    let token = cookie(headers, CSRF)?.ok_or(Status::FORBIDDEN)?;
    let header = headers
        .get("x-csrf-token")
        .and_then(|h| h.to_str().ok())
        .ok_or(Status::FORBIDDEN)?;
    if !(matches_hash(token, &principal.csrf_hash) && matches_hash(header, &principal.csrf_hash)) {
        return Err(Status::FORBIDDEN);
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub struct TrustedProxy(pub Option<std::net::IpAddr>);

pub(crate) fn client_ip(parts: &Parts) -> std::net::IpAddr {
    let Some(peer) = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip())
    else {
        return std::net::Ipv4Addr::UNSPECIFIED.into();
    };
    if parts.extensions.get::<TrustedProxy>().and_then(|p| p.0) == Some(peer)
        && let Some(ip) = parts
            .headers
            .get("x-bigit-client-ip")
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.parse().ok())
    {
        return ip;
    }
    peer
}

pub(crate) trait Requirement {
    const ACCESS: IdentityAccess;
    /// Whether a personal access token may satisfy the requirement (docs/API.md
    /// "Conventions"). Only plain signed-in access can: tokens never carry sudo mode,
    /// never complete a pending sign-in and never act as a browser session.
    const TOKENS: bool = false;
}
macro_rules! access {
    ($($name:ident),*)=>{$(pub(crate) struct $name;
    impl Requirement for $name {const ACCESS:IdentityAccess=IdentityAccess::$name;})*}
}
access!(Public, Pending, Sudo, AdminSudo);
/// A signed-in browser session or a personal access token (`read_api` for safe methods,
/// `api` for the others; docs/API.md "Conventions").
pub(crate) struct Authenticated;
impl Requirement for Authenticated {
    const ACCESS: IdentityAccess = IdentityAccess::Authenticated;
    const TOKENS: bool = true;
}
/// A signed-in browser session only: session management, sudo, password and email
/// confirmation, notification settings and the event stream. A token is not a credential
/// here, so the request is answered as an anonymous one.
pub(crate) struct Session;
impl Requirement for Session {
    const ACCESS: IdentityAccess = IdentityAccess::Authenticated;
}

pub type RateWindow = std::sync::Arc<std::sync::OnceLock<db::Window>>;
pub(crate) struct Authorized<R> {
    window: RateWindow,
    pub(crate) pool: PgPool,
    /// The session's principal, or for a personal access token a principal without a
    /// session (`id` 0, never in sudo mode, never an administrator, no CSRF secret).
    principal: Option<db::Principal>,
    ip: String,
    user_agent: Option<String>,
    csrf: Option<SecretString>,
    requirement: PhantomData<R>,
}

impl<R> Authorized<R> {
    pub(crate) fn principal(&self) -> ApiResult<&db::Principal> {
        self.principal.as_ref().ok_or(Status::UNAUTHORIZED)
    }
    /// The client address (the trusted proxy's `X-BiGit-Client-IP`, else the peer).
    pub(crate) fn ip(&self) -> &str {
        &self.ip
    }
    fn new_session<'a>(&'a self, cookies: &'a Cookies) -> db::NewSession<'a> {
        db::NewSession {
            previous: self.principal.as_ref().map(|p| p.id),
            token_hash: &cookies.session_hash,
            csrf_hash: &cookies.csrf_hash,
            ip: &self.ip,
            user_agent: self.user_agent.as_deref(),
        }
    }
    pub(crate) async fn limit(&self, kind: &str, identifier: &str) -> ApiResult<()> {
        let hash = digest(&format!(
            "{kind}|{}|{}",
            self.ip,
            identifier.to_ascii_lowercase()
        ));
        let window = db::throttle(&self.pool, &format!("{hash:x?}"), db::Limit::STRICT)
            .await
            .map_err(internal)?;
        let allowed = window.allowed;
        let _ = self.window.set(window);
        if !allowed {
            return Err(Status::TOO_MANY_REQUESTS);
        }
        Ok(())
    }
}

impl<R: Requirement + Send, S: Sync> FromRequestParts<S> for Authorized<R> {
    type Rejection = Status;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> ApiResult<Self> {
        let pool = parts
            .extensions
            .get::<PgPool>()
            .ok_or(Status::INTERNAL_SERVER_ERROR)?
            .clone();
        let headers = &parts.headers;
        let mutation = !matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS);
        // Tokens are not sent by browsers on their own, so token requests need neither the
        // Origin check nor a CSRF token. A session cookie always wins (API.md order).
        if R::TOKENS
            && cookie(headers, SESSION)?.is_none()
            && let Some(raw) = crate::tokens::presented(headers)
        {
            let scope = if mutation {
                crate::tokens::RequireScope::Api
            } else {
                crate::tokens::RequireScope::ReadApi
            };
            let user_id = scope.resolve(&pool, raw).await?;
            return Ok(Self {
                pool,
                principal: Some(db::Principal::token(user_id)),
                ip: client_ip(parts).to_string(),
                user_agent: None,
                csrf: None,
                window: parts
                    .extensions
                    .get::<RateWindow>()
                    .cloned()
                    .unwrap_or_default(),
                requirement: PhantomData,
            });
        }
        if mutation
            && headers.get(header::ORIGIN).and_then(|h| h.to_str().ok())
                != Some(bigit_mail::origin().as_str())
        {
            return Err(Status::FORBIDDEN);
        }
        let principal = match cookie(headers, SESSION)? {
            Some(token) => db::resolve(&pool, &digest(token)).await.map_err(internal)?,
            None => None,
        };
        if mutation && let Some(p) = &principal {
            check_csrf(headers, p)?;
            if p.impersonator_id.is_some() && parts.uri.path() != "/api/v1/auth/logout" {
                return Err(Status::FORBIDDEN);
            }
        }
        if principal.as_ref().is_some_and(|p| p.enrollment_required)
            && !matches!(
                parts.uri.path(),
                "/api/v1/user"
                    | "/api/v1/csrf"
                    | "/api/v1/auth/logout"
                    | "/api/v1/auth/login"
                    | "/api/v1/auth/sudo"
                    | "/api/v1/user/totp/setup"
                    | "/api/v1/user/totp/enable"
                    | "/api/v1/user/webauthn/register/start"
                    | "/api/v1/user/webauthn/register/finish"
            )
        {
            return Err(Status::FORBIDDEN);
        }
        let verified = principal.as_ref().is_some_and(|p| p.mfa_verified);
        let admin = principal.as_ref().is_some_and(|p| p.is_admin);
        let elevated = principal.as_ref().is_some_and(|p| p.sudo);
        if !policy::can_identity(principal.is_some(), verified, admin, elevated, R::ACCESS) {
            return Err(match R::ACCESS {
                IdentityAccess::AdminSudo if !admin => Status::NOT_FOUND,
                _ if !verified => Status::UNAUTHORIZED,
                _ => Status::FORBIDDEN,
            });
        }
        let ip = client_ip(parts).to_string();
        let user_agent = headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.chars().take(256).collect());
        let csrf = cookie(headers, CSRF)?.map(SecretString::from);
        Ok(Self {
            pool,
            principal,
            ip,
            user_agent,
            csrf,
            window: parts
                .extensions
                .get::<RateWindow>()
                .cloned()
                .unwrap_or_default(),
            requirement: PhantomData,
        })
    }
}

/// The signed-in user and whether the session is in sudo mode, for the namespace policy
/// extractor: the same rules as `Authorized<Authenticated>` (session or personal access
/// token; a token is never in sudo mode).
pub async fn authenticated(parts: &mut Parts) -> ApiResult<(i64, bool)> {
    let auth = Authorized::<Authenticated>::from_request_parts(parts, &()).await?;
    let user = auth.principal()?;
    Ok((user.user_id, user.sudo))
}

struct Cookies {
    headers: HeaderMap,
    session_hash: [u8; 32],
    csrf_hash: [u8; 32],
}

impl Cookies {
    fn build(session: &str, csrf: &str, age: u32) -> ApiResult<Self> {
        let mut headers = HeaderMap::new();
        for (name, value) in [(SESSION, session), (CSRF, csrf)] {
            let mut header = HeaderValue::from_str(&format!(
                "{name}={value}; Max-Age={age}; Path=/; HttpOnly; Secure; SameSite=Lax"
            ))
            .map_err(internal)?;
            header.set_sensitive(true);
            headers.append(header::SET_COOKIE, header);
        }
        Ok(Self {
            headers,
            session_hash: digest(session),
            csrf_hash: digest(csrf),
        })
    }
    fn fresh() -> ApiResult<Self> {
        Self::build(
            crypto::token().map_err(crypto_error)?.expose_secret(),
            crypto::token().map_err(crypto_error)?.expose_secret(),
            30 * 86400,
        )
    }
    fn clear() -> ApiResult<HeaderMap> {
        Ok(Self::build("", "", 0)?.headers)
    }
}

fn user(row: db::Account) -> User {
    User {
        avatar_path: row.avatar_path,
        theme: Some(row.theme),
        locale: Some(row.locale),
        impersonator_id: None,
        sudo_expires_at: None,
        id: row.id,
        username: row.username,
        email: row.email,
        name: row.name,
        is_admin: row.is_admin,
        totp_enabled: row.totp_enabled,
        enrollment_required: row.enrollment_required,
        default_visibility: row.default_visibility,
    }
}

async fn state(
    pool: &PgPool,
    id: i64,
    pending: Option<&db::Credentials>,
    cookies: Cookies,
) -> ApiResult<Response> {
    let (user, mfa_methods) = if let Some(row) = pending {
        let mut methods = Vec::new();
        if row.totp_enabled {
            methods.extend(["totp".into(), "recovery".into()]);
        }
        if row.has_passkey {
            methods.push("webauthn".into());
        }
        (None, methods)
    } else {
        (
            Some(user(db::account(pool, id).await.map_err(internal)?)),
            vec![],
        )
    };
    Ok((
        cookies.headers,
        Json(AuthState {
            user,
            mfa_required: pending.is_some(),
            mfa_methods,
        }),
    )
        .into_response())
}

async fn password<R>(
    auth: &Authorized<R>,
    login: &str,
    password: SecretString,
    sudo: bool,
) -> ApiResult<(Cookies, db::Credentials)> {
    if login.is_empty() || login.len() > 254 || password.expose_secret().len() > 512 {
        return Err(Status::BAD_REQUEST);
    }
    auth.limit("password", login).await?;
    let record = db::credentials(&auth.pool, login).await.map_err(internal)?;
    let hash = record
        .as_ref()
        .and_then(|u| u.password_hash.as_deref())
        .map(SecretString::from);
    let verified = crypto::verify_password(password, hash)
        .await
        .map_err(crypto_error)?;
    let Some(row) = record.as_ref().filter(|u| u.active && verified.valid) else {
        db::failed(&auth.pool, record.as_ref().map(|r| r.id))
            .await
            .map_err(internal)?;
        return Err(Status::UNAUTHORIZED);
    };
    let cookies = Cookies::fresh()?;
    db::login(
        &auth.pool,
        row,
        verified.replacement.as_ref().map(|s| s.expose_secret()),
        &auth.new_session(&cookies),
        sudo,
    )
    .await
    .map_err(|_| Status::UNAUTHORIZED)?;
    Ok((cookies, record.ok_or(Status::UNAUTHORIZED)?))
}

async fn login(auth: Authorized<Public>, Json(input): Json<api::Login>) -> ApiResult<Response> {
    let (cookies, row) = password(&auth, input.login.trim(), input.password.into(), false).await?;
    state(
        &auth.pool,
        row.id,
        (row.totp_enabled || row.has_passkey).then_some(&row),
        cookies,
    )
    .await
}

async fn forgot_password(
    auth: Authorized<Public>,
    Json(input): Json<api::ForgotPassword>,
) -> ApiResult<Status> {
    let email = input.email.trim();
    if email.len() > 254 || email.is_empty() {
        return Err(Status::BAD_REQUEST);
    }
    auth.limit("forgot", email).await?;
    let nonce = crypto::token().map_err(crypto_error)?;
    let token = master()
        .await?
        .reset_token(nonce.expose_secret())
        .map_err(crypto_error)?;
    db::forgot_password(
        &auth.pool,
        email,
        &digest(token.expose_secret()),
        nonce.expose_secret(),
    )
    .await
    .map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

async fn reset_password(
    auth: Authorized<Public>,
    Json(input): Json<api::ResetPassword>,
) -> ApiResult<Response> {
    auth.limit("reset", "password").await?;
    if input.token.len() != 43 {
        return Err(Status::NOT_FOUND);
    }
    let encoded = crypto::hash_password(input.password.into())
        .await
        .map_err(crypto_error)?;
    let ok = db::reset_password(&auth.pool, &digest(&input.token), encoded.expose_secret())
        .await
        .map_err(internal)?;
    if !ok {
        return Err(Status::NOT_FOUND);
    }
    Ok((Cookies::clear()?, Status::NO_CONTENT).into_response())
}
async fn sudo(
    auth: Authorized<Session>,
    Json(input): Json<api::Reauthenticate>,
) -> ApiResult<Response> {
    let account = db::account(&auth.pool, auth.principal()?.user_id)
        .await
        .map_err(internal)?;
    let (cookies, _) = password(&auth, &account.username, input.password.into(), true).await?;
    Ok((cookies.headers, Status::NO_CONTENT).into_response())
}
async fn csrf(auth: Authorized<Public>) -> ApiResult<Json<api::Csrf>> {
    let csrf = auth
        .csrf
        .as_ref()
        .ok_or(Status::UNAUTHORIZED)?
        .expose_secret();
    if !matches_hash(csrf, &auth.principal()?.csrf_hash) {
        return Err(Status::FORBIDDEN);
    }
    Ok(Json(api::Csrf { token: csrf.into() }))
}
async fn current(auth: Authorized<Authenticated>) -> ApiResult<Json<User>> {
    let p = auth.principal()?;
    let mut account = user(db::account(&auth.pool, p.user_id).await.map_err(internal)?);
    account.impersonator_id = p.impersonator_id;
    account.sudo_expires_at = p.sudo_until.clone();
    Ok(Json(account))
}
async fn impersonate(auth: Authorized<AdminSudo>, Path(id): Path<i64>) -> ApiResult<Response> {
    let actor = auth.principal()?.user_id;
    if actor == id {
        return Err(Status::BAD_REQUEST);
    }
    auth.limit("impersonate", &actor.to_string()).await?;
    let cookies = Cookies::build(
        crypto::token().map_err(crypto_error)?.expose_secret(),
        crypto::token().map_err(crypto_error)?.expose_secret(),
        900,
    )?;
    if !db::impersonate(&auth.pool, actor, id, auth.new_session(&cookies))
        .await
        .map_err(internal)?
    {
        return Err(Status::NOT_FOUND);
    }
    Ok((cookies.headers, Status::NO_CONTENT).into_response())
}
async fn logout(auth: Authorized<Public>) -> ApiResult<Response> {
    let p = auth.principal()?;
    db::revoke(&auth.pool, p.user_id, p.id)
        .await
        .map_err(internal)?;
    Ok((Cookies::clear()?, Status::NO_CONTENT).into_response())
}
async fn invite(
    auth: Authorized<AdminSudo>,
    Json(input): Json<api::Invite>,
) -> ApiResult<Json<User>> {
    if !bigit_mail::valid_account(&input.username, &input.email, &input.name) {
        return Err(Status::BAD_REQUEST);
    }
    let nonce = crypto::token().map_err(crypto_error)?;
    let token = master()
        .await?
        .invite_token(nonce.expose_secret())
        .map_err(crypto_error)?;
    let account = db::invite(
        &auth.pool,
        Some(auth.principal()?.user_id),
        &input.username,
        &input.email,
        &input.name,
        &digest(token.expose_secret()),
        Some(nonce.expose_secret()),
    )
    .await
    .map_err(|error| {
        // A taken username, path or email address is the caller's to fix; anything else is ours.
        if error
            .as_database_error()
            .is_some_and(|e| e.is_unique_violation())
        {
            Status::CONFLICT
        } else {
            internal(error)
        }
    })?;
    Ok(Json(user(account)))
}
async fn accept(
    auth: Authorized<Public>,
    Path(token): Path<String>,
    Json(input): Json<api::AcceptInvite>,
) -> ApiResult<Response> {
    auth.limit("accept", "invitation").await?;
    if token.len() != 43 {
        return Err(Status::NOT_FOUND);
    }
    let encoded = crypto::hash_password(input.password.into())
        .await
        .map_err(crypto_error)?;
    let cookies = Cookies::fresh()?;
    let id = db::accept(
        &auth.pool,
        &digest(&token),
        encoded.expose_secret(),
        &auth.new_session(&cookies),
    )
    .await
    .map_err(internal)?
    .ok_or(Status::NOT_FOUND)?;
    state(&auth.pool, id, None, cookies).await
}

async fn setup(auth: Authorized<Sudo>) -> ApiResult<Json<api::TotpSetup>> {
    let id = auth.principal()?.user_id;
    auth.limit("totp-setup", &id.to_string()).await?;
    let account = db::account(&auth.pool, id).await.map_err(internal)?;
    let enrollment = master()
        .await?
        .enroll(id, account.username)
        .await
        .map_err(crypto_error)?;
    if !db::setup(&auth.pool, id, &enrollment.encrypted)
        .await
        .map_err(internal)?
    {
        return Err(Status::BAD_REQUEST);
    }
    Ok(Json(api::TotpSetup {
        otpauth_uri: enrollment.uri,
        qr_svg: enrollment.svg,
    }))
}

enum MethodKind {
    Enable,
    Verify,
    Recover,
}

async fn confirm<R>(auth: Authorized<R>, code: &str, kind: MethodKind) -> ApiResult<Response> {
    let id = auth.principal()?.user_id;
    auth.limit("mfa", &id.to_string()).await?;
    let enabling = matches!(kind, MethodKind::Enable);
    let cookies = Cookies::fresh()?;
    let recovery_codes = if enabling {
        Some(crypto::recovery_codes().map_err(crypto_error)?)
    } else {
        None
    };
    let hashes = recovery_codes
        .as_ref()
        .map(|codes| codes.iter().map(|c| digest(c).to_vec()).collect::<Vec<_>>());
    let encrypted;
    let recovery;
    let proof = if matches!(kind, MethodKind::Recover) {
        recovery = digest(code);
        Some(db::Proof::Recovery(&recovery))
    } else {
        encrypted = db::seed(&auth.pool, id, !enabling)
            .await
            .map_err(internal)?
            .ok_or(Status::BAD_REQUEST)?;
        master()
            .await?
            .check_step(id, &encrypted, code)
            .map_err(crypto_error)?
            .map(|step| db::Proof::Otp {
                step,
                encrypted: &encrypted,
            })
    };
    let accepted = if let Some(proof) = proof {
        db::confirm(
            &auth.pool,
            id,
            proof,
            hashes.as_deref(),
            &auth.new_session(&cookies),
        )
        .await
        .map_err(internal)?
    } else {
        false
    };
    if !accepted {
        db::failed(&auth.pool, Some(id)).await.map_err(internal)?;
        return Err(Status::UNAUTHORIZED);
    }
    if let Some(recovery_codes) = recovery_codes {
        Ok((cookies.headers, Json(api::RecoveryCodes { recovery_codes })).into_response())
    } else {
        state(&auth.pool, id, None, cookies).await
    }
}
async fn enable(auth: Authorized<Sudo>, Json(input): Json<api::Code>) -> ApiResult<Response> {
    confirm(auth, &input.code, MethodKind::Enable).await
}
async fn verify(auth: Authorized<Pending>, Json(input): Json<api::Code>) -> ApiResult<Response> {
    confirm(auth, &input.code, MethodKind::Verify).await
}
async fn recover(auth: Authorized<Pending>, Json(input): Json<api::Code>) -> ApiResult<Response> {
    confirm(auth, &input.code, MethodKind::Recover).await
}

#[derive(serde::Deserialize)]
struct Page {
    cursor: Option<i64>,
    per_page: Option<i64>,
}
async fn sessions(auth: Authorized<Session>, Query(page): Query<Page>) -> ApiResult<Response> {
    let p = auth.principal()?;
    let cursor = page.cursor.unwrap_or(0);
    let take = page.per_page.unwrap_or(20);
    if cursor < 0 || !(1..=100).contains(&take) {
        return Err(Status::BAD_REQUEST);
    }
    let mut rows = db::sessions(&auth.pool, p.user_id, cursor, take + 1)
        .await
        .map_err(internal)?;
    let mut headers = HeaderMap::new();
    if rows.len() > take as usize {
        rows.pop();
        let next = rows.last().ok_or(Status::INTERNAL_SERVER_ERROR)?.id;
        headers.insert(
            "x-next-cursor",
            HeaderValue::from_str(&next.to_string()).map_err(internal)?,
        );
        headers.insert(
            header::LINK,
            HeaderValue::from_str(&format!(
                "</api/v1/user/sessions?cursor={next}&per_page={take}>; rel=\"next\""
            ))
            .map_err(internal)?,
        );
    }
    let list = rows
        .into_iter()
        .map(|r| api::Session {
            id: r.id,
            user_agent: r.user_agent,
            last_seen_at: r.last_seen_at,
            expires_at: r.expires_at,
            current: r.id == p.id,
            impersonator_id: r.impersonator_id,
        })
        .collect::<Vec<_>>();
    Ok((headers, Json(list)).into_response())
}
async fn revoke(auth: Authorized<Session>, Path(id): Path<i64>) -> ApiResult<Response> {
    let p = auth.principal()?;
    if !db::revoke(&auth.pool, p.user_id, id)
        .await
        .map_err(internal)?
    {
        return Err(Status::NOT_FOUND);
    }
    let headers = if p.id == id {
        Cookies::clear()?
    } else {
        HeaderMap::new()
    };
    Ok((headers, Status::NO_CONTENT).into_response())
}

#[cfg(test)]
pub(crate) mod tests;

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
pub(crate) use profile::{AvatarQuery, image_response, known_version, reencode};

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

/// Why a signed-in browser session was refused (docs/API.md "Errors"). The API envelope
/// adds `code` and a precise `detail` to the problem response, and the request log line
/// carries the code. Only reasons that tell the caller nothing new are listed: each one
/// needs a session cookie (or the signed-in user's own password) to be observed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// `POST /auth/sudo`, revealing a CI/CD variable: the password is not the signed-in
    /// user's password.
    WrongPassword,
    /// The same requests: the account is soft-locked after repeated failures (`Retry-After`).
    AccountLocked,
    /// The sign-in and re-authentication limit for this address and account (`Retry-After`).
    RateLimited,
    /// Password hashing is at capacity; retry shortly.
    Busy,
    /// A session cookie was sent, but the session is expired, revoked or rotated.
    SessionExpired,
    /// The session still waits for its second factor (TOTP, recovery code or passkey).
    SecondFactorRequired,
    /// The CSRF cookie or header is missing or does not match the session.
    Csrf,
    /// A state-changing request without this instance's `Origin`.
    Origin,
    /// The route needs sudo mode and the session is not (or no longer) in it.
    SudoRequired,
    /// Read-only impersonation sessions cannot change anything.
    ReadOnlySession,
    /// Forced two-factor enrollment is due.
    EnrollmentRequired,
}

impl Refusal {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::WrongPassword => "wrong_password",
            Self::AccountLocked => "account_locked",
            Self::RateLimited => "rate_limited",
            Self::Busy => "busy",
            Self::SessionExpired => "session_expired",
            Self::SecondFactorRequired => "second_factor_required",
            Self::Csrf => "csrf_failed",
            Self::Origin => "origin_mismatch",
            Self::SudoRequired => "sudo_required",
            Self::ReadOnlySession => "read_only_session",
            Self::EnrollmentRequired => "enrollment_required",
        }
    }
    pub(crate) fn status(self) -> Status {
        match self {
            Self::WrongPassword | Self::SessionExpired | Self::SecondFactorRequired => {
                Status::UNAUTHORIZED
            }
            Self::AccountLocked | Self::RateLimited | Self::Busy => Status::TOO_MANY_REQUESTS,
            Self::Csrf
            | Self::Origin
            | Self::SudoRequired
            | Self::ReadOnlySession
            | Self::EnrollmentRequired => Status::FORBIDDEN,
        }
    }
    pub(crate) fn detail(self) -> &'static str {
        match self {
            Self::WrongPassword => "The password is incorrect.",
            Self::AccountLocked => "The account is locked after too many failed attempts.",
            Self::RateLimited => "Too many attempts.",
            Self::Busy => "The server is busy.",
            Self::SessionExpired => "The session has expired.",
            Self::SecondFactorRequired => "Two-factor authentication is not complete.",
            Self::Csrf => "The CSRF token does not match the session.",
            Self::Origin => "The request origin is not allowed.",
            Self::SudoRequired => "Re-authentication (sudo mode) is required.",
            Self::ReadOnlySession => "The session is read-only.",
            Self::EnrollmentRequired => "Two-factor enrollment is required.",
        }
    }
}

/// The request's refusal, set at most once by the identity extractor or a handler and
/// read by the API envelope (`routes.rs`).
pub type ProblemSlot = std::sync::Arc<std::sync::OnceLock<Refusal>>;

/// Records and logs a refusal of a request that presented a session; returns its status.
/// The log line carries the reason, the user (when known) and the request id, never the
/// password, a token or a cookie.
fn refuse(parts: &Parts, user_id: Option<i64>, refusal: Refusal) -> Status {
    record(
        parts.extensions.get::<ProblemSlot>(),
        request_id(&parts.headers),
        user_id,
        refusal,
    )
}

fn request_id(headers: &HeaderMap) -> Option<&str> {
    headers.get("x-request-id").and_then(|v| v.to_str().ok())
}

fn record(
    slot: Option<&ProblemSlot>,
    request_id: Option<&str>,
    user_id: Option<i64>,
    refusal: Refusal,
) -> Status {
    if let Some(slot) = slot {
        let _ = slot.set(refusal);
    }
    tracing::warn!(
        reason = refusal.code(),
        user_id,
        request_id,
        "request refused"
    );
    refusal.status()
}

pub(crate) struct Authorized<R> {
    window: RateWindow,
    problem: Option<ProblemSlot>,
    request_id: Option<String>,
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
        self.limit_with(kind, identifier, db::Limit::STRICT).await
    }
    /// Count one request against a `kind|ip|identifier` bucket under `limit`.
    pub(crate) async fn limit_with(
        &self,
        kind: &str,
        identifier: &str,
        limit: db::Limit,
    ) -> ApiResult<()> {
        let hash = digest(&format!(
            "{kind}|{}|{}",
            self.ip,
            identifier.to_ascii_lowercase()
        ));
        let window = db::throttle(&self.pool, &format!("{hash:x?}"), limit)
            .await
            .map_err(internal)?;
        let allowed = window.allowed;
        let _ = self.window.set(window);
        if !allowed {
            return Err(self.refuse(Refusal::RateLimited));
        }
        Ok(())
    }
    /// Records and logs why this request is refused; returns the status to answer with.
    pub(crate) fn refuse(&self, refusal: Refusal) -> Status {
        record(
            self.problem.as_ref(),
            self.request_id.as_deref(),
            self.principal.as_ref().map(|p| p.user_id),
            refusal,
        )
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
        let token_user = if !R::TOKENS {
            None
        } else if let Some(user) = parts.extensions.get::<crate::mcp::ActingUser>() {
            // A tool call of the MCP endpoint, which has checked its token.
            Some(user.0.user_id)
        } else if cookie(headers, SESSION)?.is_none()
            && let Some(raw) = crate::tokens::presented(headers)
        {
            let scope = if mutation {
                crate::tokens::RequireScope::Api
            } else {
                crate::tokens::RequireScope::ReadApi
            };
            Some(scope.resolve(&pool, raw).await?)
        } else {
            None
        };
        if let Some(user_id) = token_user {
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
                problem: parts.extensions.get::<ProblemSlot>().cloned(),
                request_id: request_id(headers).map(str::to_owned),
                requirement: PhantomData,
            });
        }
        let presented = cookie(headers, SESSION)?;
        if mutation
            && headers.get(header::ORIGIN).and_then(|h| h.to_str().ok())
                != Some(bigit_mail::origin().as_str())
        {
            return Err(if presented.is_some() {
                refuse(parts, None, Refusal::Origin)
            } else {
                Status::FORBIDDEN
            });
        }
        let principal = match presented {
            Some(token) => db::resolve(&pool, &digest(token)).await.map_err(internal)?,
            None => None,
        };
        let user_id = principal.as_ref().map(|p| p.user_id);
        if mutation && let Some(p) = &principal {
            match check_csrf(headers, p) {
                Err(Status::FORBIDDEN) => return Err(refuse(parts, user_id, Refusal::Csrf)),
                other => other?,
            }
            if p.impersonator_id.is_some() && parts.uri.path() != "/api/v1/auth/logout" {
                return Err(refuse(parts, user_id, Refusal::ReadOnlySession));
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
            return Err(refuse(parts, user_id, Refusal::EnrollmentRequired));
        }
        let verified = principal.as_ref().is_some_and(|p| p.mfa_verified);
        let admin = principal.as_ref().is_some_and(|p| p.is_admin);
        let elevated = principal.as_ref().is_some_and(|p| p.sudo);
        if !policy::can_identity(principal.is_some(), verified, admin, elevated, R::ACCESS) {
            let sudo = matches!(R::ACCESS, IdentityAccess::Sudo | IdentityAccess::AdminSudo);
            return Err(match R::ACCESS {
                IdentityAccess::AdminSudo if !admin => Status::NOT_FOUND,
                _ if principal.is_none() && presented.is_some() => {
                    refuse(parts, None, Refusal::SessionExpired)
                }
                _ if principal.is_some()
                    && !verified
                    && !matches!(R::ACCESS, IdentityAccess::Pending) =>
                {
                    refuse(parts, user_id, Refusal::SecondFactorRequired)
                }
                _ if !verified => Status::UNAUTHORIZED,
                _ if sudo && !elevated => refuse(parts, user_id, Refusal::SudoRequired),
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
            problem: parts.extensions.get::<ProblemSlot>().cloned(),
            request_id: request_id(headers).map(str::to_owned),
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

/// Why the signed-in user's password was not accepted ([`Authorized::reauthenticate`]).
pub(crate) enum Denied {
    Status(Status),
    /// The account is soft-locked for this many more seconds.
    Locked(Status, i32),
}

impl From<Status> for Denied {
    fn from(status: Status) -> Self {
        Self::Status(status)
    }
}

impl Denied {
    pub(crate) fn answer(self) -> ApiResult<Response> {
        match self {
            Self::Status(status) => Err(status),
            Self::Locked(status, seconds) => {
                Ok((status, [(header::RETRY_AFTER, seconds.to_string())]).into_response())
            }
        }
    }
}

impl Authorized<Session> {
    /// Proves the signed-in user's current password again, exactly as typed. Attempts count
    /// against `bucket`, and wrong ones towards the account's soft lock. Every refusal
    /// carries a reason (docs/API.md).
    pub(crate) async fn reauthenticate(
        &self,
        password: String,
        bucket: &str,
        limit: db::Limit,
    ) -> Result<(db::Credentials, crypto::Verification), Denied> {
        let user_id = self.principal()?.user_id;
        let password = SecretString::from(password);
        if password.expose_secret().is_empty() || password.expose_secret().len() > 512 {
            return Err(Status::BAD_REQUEST.into());
        }
        let Some(account) = db::reauthentication(&self.pool, user_id)
            .await
            .map_err(internal)?
        else {
            return Err(self.refuse(Refusal::SessionExpired).into());
        };
        if let Some(seconds) = account.locked_seconds {
            // The signed-in user already gets an email when the lock starts; the session
            // proves who they are, so the lock and its end are theirs to know.
            return Err(Denied::Locked(self.refuse(Refusal::AccountLocked), seconds));
        }
        self.limit_with(bucket, &account.username, limit).await?;
        let hash = account
            .credentials
            .password_hash
            .clone()
            .map(SecretString::from);
        let verified = match crypto::verify_password(password, hash).await {
            Ok(verified) => verified,
            Err(crypto::Error::Busy) => return Err(self.refuse(Refusal::Busy).into()),
            Err(error) => return Err(crypto_error(error).into()),
        };
        if !verified.valid {
            db::failed(&self.pool, Some(user_id))
                .await
                .map_err(internal)?;
            return Err(self.refuse(Refusal::WrongPassword).into());
        }
        if !account.credentials.active {
            // Blocked or turned into a bot since the session was resolved.
            return Err(self.refuse(Refusal::SessionExpired).into());
        }
        Ok((account.credentials, verified))
    }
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
        namespace_id: row.namespace_id,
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
        false,
    )
    .await
    .map_err(login_error)?;
    Ok((cookies, record.ok_or(Status::UNAUTHORIZED)?))
}

/// A sign-in or re-authentication transaction failed after the password was verified.
/// `RowNotFound` means the account or the presented session changed in between (a
/// concurrent rotation, lock or factor change): the request is refused as unauthenticated.
/// Anything else is a server fault and is logged, never reported as bad credentials.
fn login_error(error: bigit_db::Error) -> Status {
    if matches!(error, bigit_db::Error::RowNotFound) {
        Status::UNAUTHORIZED
    } else {
        tracing::error!(%error, "sign-in transaction failed");
        Status::INTERNAL_SERVER_ERROR
    }
}

async fn login(auth: Authorized<Public>, Json(input): Json<api::Login>) -> ApiResult<Response> {
    let (cookies, row) = password(&auth, input.login.trim(), input.password.into()).await?;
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
/// `POST /auth/sudo`: proves the signed-in user's current password again and rotates the
/// session into a 10-minute sudo window. Every refusal carries a reason (docs/API.md).
async fn sudo(
    auth: Authorized<Session>,
    Json(input): Json<api::Reauthenticate>,
) -> ApiResult<Response> {
    let user_id = auth.principal()?.user_id;
    // The sign-in bucket for this address and account: re-authentication shares it.
    let (credentials, verified) = match auth
        .reauthenticate(input.password, "password", db::Limit::STRICT)
        .await
    {
        Ok(proof) => proof,
        Err(denied) => return denied.answer(),
    };
    let cookies = Cookies::fresh()?;
    match db::login(
        &auth.pool,
        &credentials,
        verified.replacement.as_ref().map(|s| s.expose_secret()),
        &auth.new_session(&cookies),
        true,
    )
    .await
    {
        Ok(()) => {}
        // The presented session was rotated or revoked by a concurrent request (another
        // sudo, a password change, a sign-out elsewhere) after it was resolved.
        Err(bigit_db::Error::RowNotFound) => return Err(auth.refuse(Refusal::SessionExpired)),
        Err(error) => return Err(login_error(error)),
    }
    tracing::info!(
        user_id,
        request_id = auth.request_id.as_deref(),
        "sudo granted"
    );
    Ok((cookies.headers, Status::NO_CONTENT).into_response())
}
async fn csrf(auth: Authorized<Public>) -> ApiResult<Json<api::Csrf>> {
    let csrf = auth
        .csrf
        .as_ref()
        .ok_or(Status::UNAUTHORIZED)?
        .expose_secret();
    // Browsers keep both cookies until they expire: a CSRF cookie without a live session
    // means the session was revoked, rotated elsewhere or timed out.
    let principal = auth
        .principal
        .as_ref()
        .ok_or_else(|| auth.refuse(Refusal::SessionExpired))?;
    if !matches_hash(csrf, &principal.csrf_hash) {
        return Err(auth.refuse(Refusal::Csrf));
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

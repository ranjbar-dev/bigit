//! Self-service TOTP disable and recovery-code regeneration (AUTH-2, AUTH-4). Both need
//! sudo mode (a password re-authentication within 15 minutes, SECURITY.md §2), like every
//! other second-factor change.
use super::*;
use db::factors::{self as factors, Outcome};

pub(super) fn register(mut router: Router) -> Router {
    router = api::totp_disable(router, disable);
    api::regenerate_recovery_codes(router, regenerate)
}

/// `DELETE /user/totp`: 204, and the session is rotated (read `GET /csrf` again); 404 when
/// TOTP is not enabled; 409 when 2FA is enforced for the user and no passkey remains.
async fn disable(auth: Authorized<Sudo>) -> ApiResult<Response> {
    let id = auth.principal()?.user_id;
    auth.limit("mfa-change", &id.to_string()).await?;
    let cookies = Cookies::fresh()?;
    match factors::disable_totp(&auth.pool, id, &auth.new_session(&cookies))
        .await
        .map_err(internal)?
    {
        Outcome::Done => Ok((cookies.headers, Status::NO_CONTENT).into_response()),
        Outcome::NotEnabled => Err(Status::NOT_FOUND),
        Outcome::Required => Err(Status::CONFLICT),
    }
}

/// `POST /user/totp/recovery_codes`: ten new codes, shown once; the old ones stop working.
async fn regenerate(auth: Authorized<Sudo>) -> ApiResult<Json<api::RecoveryCodes>> {
    let id = auth.principal()?.user_id;
    auth.limit("mfa-change", &id.to_string()).await?;
    let recovery_codes = crypto::recovery_codes().map_err(crypto_error)?;
    let hashes = recovery_codes
        .iter()
        .map(|c| digest(c).to_vec())
        .collect::<Vec<_>>();
    match factors::replace_recovery_codes(&auth.pool, id, &hashes)
        .await
        .map_err(internal)?
    {
        Outcome::Done => Ok(Json(api::RecoveryCodes { recovery_codes })),
        Outcome::NotEnabled | Outcome::Required => Err(Status::NOT_FOUND),
    }
}

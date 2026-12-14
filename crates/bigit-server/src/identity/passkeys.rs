use super::*;
use db::passkeys as keys;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use webauthn_rs::prelude::{
    DiscoverableAuthentication, Passkey, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential, Url, Uuid, Webauthn, WebauthnBuilder,
};

const CHALLENGE: &str = "__Host-bigit_webauthn";

pub(super) fn register(mut router: Router) -> Router {
    router = api::register_start(router, register_start);
    router = api::register_finish(router, register_finish);
    router = api::webauthn_login_start(router, login_start);
    router = api::webauthn_login_finish(router, login_finish);
    router = api::passkeys(router, list);
    api::delete_passkey(router, delete)
}

fn provider() -> ApiResult<Webauthn> {
    let origin = Url::parse(&bigit_mail::origin()).map_err(internal)?;
    let rp = origin.domain().ok_or(Status::INTERNAL_SERVER_ERROR)?;
    if origin.scheme() != "https" && !(rp == "localhost" && origin.scheme() == "http") {
        return Err(Status::INTERNAL_SERVER_ERROR);
    }
    WebauthnBuilder::new(rp, &origin)
        .map_err(internal)?
        .rp_name("BiGit")
        .build()
        .map_err(internal)
}

// The client receives only the public challenge and an opaque random handle.
// All library state remains server-side and is consumed before verification.
async fn begin<R, T: Serialize>(
    auth: &Authorized<R>,
    kind: &str,
    public_key: Value,
    state: T,
) -> ApiResult<Response> {
    let token = crypto::token().map_err(crypto_error)?;
    let value = serde_json::to_value(state).map_err(internal)?;
    keys::save(
        &auth.pool,
        &digest(token.expose_secret()),
        auth.principal.as_ref().map(|p| p.id),
        kind,
        &value,
    )
    .await
    .map_err(internal)?;
    let mut cookie = HeaderValue::from_str(&format!(
        "{CHALLENGE}={}; Max-Age=300; Path=/; HttpOnly; Secure; SameSite=Strict",
        token.expose_secret()
    ))
    .map_err(internal)?;
    cookie.set_sensitive(true);
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(api::WebauthnChallenge { public_key }),
    )
        .into_response())
}

async fn consume<R, T: DeserializeOwned>(
    auth: &Authorized<R>,
    headers: &HeaderMap,
    kind: &str,
) -> ApiResult<T> {
    let token = cookie(headers, CHALLENGE)?.ok_or(Status::UNAUTHORIZED)?;
    let value = keys::consume(
        &auth.pool,
        &digest(token),
        auth.principal.as_ref().map(|p| p.id),
        kind,
    )
    .await
    .map_err(internal)?
    .ok_or(Status::UNAUTHORIZED)?;
    serde_json::from_value(value).map_err(internal)
}

async fn register_start(auth: Authorized<Sudo>) -> ApiResult<Response> {
    let id = auth.principal()?.user_id;
    auth.limit("passkey-register", &id.to_string()).await?;
    let row = keys::registration(&auth.pool, id).await.map_err(internal)?;
    let handle = Uuid::parse_str(&row.handle).map_err(internal)?;
    let (challenge, state) = provider()?
        .start_passkey_registration(handle, &row.username, &row.name, Some(row.exclude))
        .map_err(internal)?;
    let mut options = serde_json::to_value(challenge.public_key).map_err(internal)?;
    // The high-level API requests UV but defaults to a non-resident credential.
    options["authenticatorSelection"]["residentKey"] = json!("required");
    options["authenticatorSelection"]["requireResidentKey"] = json!(true);
    begin(&auth, "register", options, state).await
}

async fn register_finish(
    auth: Authorized<Sudo>,
    headers: HeaderMap,
    Json(input): Json<api::RegisterPasskey>,
) -> ApiResult<Response> {
    let id = auth.principal()?.user_id;
    let challenge: PasskeyRegistration = consume(&auth, &headers, "register").await?;
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err(Status::BAD_REQUEST);
    }
    let credential: RegisterPublicKeyCredential =
        serde_json::from_value(input.credential).map_err(|_| Status::BAD_REQUEST)?;
    if credential.type_ != "public-key"
        || credential.extensions.cred_props.as_ref().and_then(|p| p.rk) == Some(false)
    {
        return Err(Status::BAD_REQUEST);
    }
    let webauthn = provider()?;
    let key = tokio::task::spawn_blocking(move || {
        webauthn.finish_passkey_registration(&credential, &challenge)
    })
    .await
    .map_err(internal)?
    .map_err(|_| Status::BAD_REQUEST)?;
    let cookies = Cookies::fresh()?;
    let row = keys::add(
        &auth.pool,
        id,
        &auth.new_session(&cookies),
        name,
        key.cred_id(),
        &serde_json::to_value(&key).map_err(internal)?,
    )
    .await
    .map_err(internal)?
    .ok_or(Status::BAD_REQUEST)?;
    Ok((cookies.headers, Json(summary(row))).into_response())
}

fn login_kind(auth: &Authorized<Public>) -> ApiResult<&'static str> {
    match &auth.principal {
        None => Ok("login"),
        Some(p) if !p.mfa_verified => Ok("mfa"),
        Some(_) => Err(Status::FORBIDDEN),
    }
}

async fn login_start(auth: Authorized<Public>) -> ApiResult<Response> {
    let kind = login_kind(&auth)?;
    auth.limit("passkey-login", kind).await?;
    let (challenge, state) = provider()?
        .start_discoverable_authentication()
        .map_err(internal)?;
    begin(
        &auth,
        kind,
        serde_json::to_value(challenge.public_key).map_err(internal)?,
        state,
    )
    .await
}

async fn login_finish(
    auth: Authorized<Public>,
    headers: HeaderMap,
    Json(input): Json<api::LoginPasskey>,
) -> ApiResult<Response> {
    let kind = login_kind(&auth)?;
    let challenge: DiscoverableAuthentication = consume(&auth, &headers, kind).await?;
    let webauthn = provider()?;
    let credential: PublicKeyCredential =
        serde_json::from_value(input.credential).map_err(|_| Status::BAD_REQUEST)?;
    if credential.type_ != "public-key" {
        return Err(Status::BAD_REQUEST);
    }
    let (handle, raw) = webauthn
        .identify_discoverable_authentication(&credential)
        .map_err(|_| Status::UNAUTHORIZED)?;
    let pending = auth.principal.as_ref().map(|p| p.user_id);
    let Some(stored) = keys::lookup(&auth.pool, &handle.to_string(), raw)
        .await
        .map_err(internal)?
        .filter(|key| pending.is_none_or(|id| id == key.user_id))
    else {
        db::failed(&auth.pool, pending).await.map_err(internal)?;
        return Err(Status::UNAUTHORIZED);
    };
    let mut key: Passkey = serde_json::from_value(stored.passkey.clone()).map_err(internal)?;
    let updated = tokio::task::spawn_blocking(move || {
        let result = webauthn
            .finish_discoverable_authentication_v2(&credential, challenge, &key)
            .ok()?;
        if !result.user_verified() {
            return None;
        }
        key.update_credential(&result)?;
        Some(key)
    })
    .await
    .map_err(internal)?;
    let Some(key) = updated else {
        db::failed(&auth.pool, Some(stored.user_id))
            .await
            .map_err(internal)?;
        return Err(Status::UNAUTHORIZED);
    };
    let cookies = Cookies::fresh()?;
    if !keys::complete(
        &auth.pool,
        &stored,
        &serde_json::to_value(key).map_err(internal)?,
        &auth.new_session(&cookies),
    )
    .await
    .map_err(internal)?
    {
        return Err(Status::UNAUTHORIZED);
    }
    state(&auth.pool, stored.user_id, None, cookies).await
}

fn summary(row: keys::Summary) -> api::Passkey {
    api::Passkey {
        id: row.id,
        name: row.name,
        created_at: row.created_at,
        last_used_at: row.last_used_at,
    }
}

async fn list(auth: Authorized<Session>, Query(page): Query<Page>) -> ApiResult<Response> {
    let cursor = page.cursor.unwrap_or(0);
    let take = page.per_page.unwrap_or(20);
    if cursor < 0 || !(1..=100).contains(&take) {
        return Err(Status::BAD_REQUEST);
    }
    let mut rows = keys::list(&auth.pool, auth.principal()?.user_id, cursor, take + 1)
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
                "</api/v1/user/webauthn?cursor={next}&per_page={take}>; rel=\"next\""
            ))
            .map_err(internal)?,
        );
    }
    Ok((
        headers,
        Json(rows.into_iter().map(summary).collect::<Vec<_>>()),
    )
        .into_response())
}

async fn delete(auth: Authorized<Sudo>, Path(id): Path<i64>) -> ApiResult<Response> {
    use db::factors::Outcome;
    let cookies = Cookies::fresh()?;
    match keys::delete(
        &auth.pool,
        auth.principal()?.user_id,
        &auth.new_session(&cookies),
        id,
    )
    .await
    .map_err(internal)?
    {
        Outcome::Done => Ok((cookies.headers, Status::NO_CONTENT).into_response()),
        Outcome::NotEnabled => Err(Status::NOT_FOUND),
        // 2FA is enforced and this is the last second factor.
        Outcome::Required => Err(Status::CONFLICT),
    }
}

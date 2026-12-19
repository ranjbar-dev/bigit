//! Personal profile: name and preferences, avatar, primary email change and
//! notification levels. Every handler goes through the identity policy extractor.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use bigit_core::profile as rules;
use bigit_db::profile::{self as store, Avatar, Changes, Confirmation};

pub(super) fn register(mut router: Router) -> Router {
    // A base64 GIF of 2 MiB is about 2.8 MB of JSON: above axum's 2 MB default.
    router = router.merge(
        api::update_profile(Router::new(), update)
            .layer(axum::extract::DefaultBodyLimit::max(3 * 1024 * 1024)),
    );
    router = api::avatar(router, avatar);
    router = api::change_email(router, change_email);
    router = api::confirm_email(router, confirm_email);
    router = api::change_password(router, change_password);
    router = api::notifications(router, notifications);
    api::set_notifications(router, set_notifications)
}

const BAD: Status = Status::BAD_REQUEST;
use bigit_core::avatar::{self as codec, Refusal};
pub(crate) use bigit_core::avatar::{PNG_BYTES as AVATAR_BYTES, reencode_png as reencode_avatar};

fn decode_avatar(encoded: &str) -> Option<Vec<u8>> {
    if encoded.len() > AVATAR_BYTES.div_ceil(3) * 4 {
        return None;
    }
    reencode_avatar(&STANDARD.decode(encoded).ok()?)
}

/// An animated upload: 413 over the size limit, 400 for anything else refused.
fn decode_gif(encoded: &str) -> Result<codec::Avatar, Status> {
    if encoded.len() > codec::GIF_BYTES.div_ceil(3) * 4 {
        return Err(Status::PAYLOAD_TOO_LARGE);
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| BAD)?;
    codec::reencode_gif(&bytes).map_err(|e| match e {
        Refusal::TooLarge => Status::PAYLOAD_TOO_LARGE,
        _ => BAD,
    })
}

/// Decode an uploaded avatar (base64 PNG still, or else base64 GIF) and re-encode it from
/// its pixels, on a blocking thread; the GIF codec also has its own time budget. 400 for
/// anything refused, 413 for a GIF over the size limit.
pub(crate) async fn reencode(png: Option<String>, gif: Option<String>) -> ApiResult<codec::Avatar> {
    match (png, gif) {
        (Some(encoded), _) => {
            let png = tokio::task::spawn_blocking(move || decode_avatar(&encoded))
                .await
                .map_err(internal)?;
            Ok(codec::Avatar {
                png: png.ok_or(BAD)?,
                gif: None,
            })
        }
        (None, Some(encoded)) => tokio::task::spawn_blocking(move || decode_gif(&encoded))
            .await
            .map_err(internal)?,
        (None, None) => Err(BAD),
    }
}

async fn respond(auth: &Authorized<Authenticated>) -> ApiResult<Json<User>> {
    let p = auth.principal()?;
    let mut account = user(db::account(&auth.pool, p.user_id).await.map_err(internal)?);
    account.impersonator_id = p.impersonator_id;
    account.sudo_expires_at = p.sudo_until.clone();
    Ok(Json(account))
}

async fn update(
    auth: Authorized<Authenticated>,
    Json(input): Json<api::UpdateProfile>,
) -> ApiResult<Json<User>> {
    let p = auth.principal()?;
    // GET /user stays reachable during forced 2FA enrollment; profile edits do not.
    if p.enrollment_required {
        return Err(Status::FORBIDDEN);
    }
    let id = p.user_id;
    let name = input.name.as_deref().map(str::trim);
    if name.is_some_and(|n| !bigit_mail::valid_name(n)) {
        return Err(BAD);
    }
    let theme = input.theme.as_deref();
    if theme.is_some_and(|t| !rules::valid_theme(t)) {
        return Err(BAD);
    }
    let locale = input
        .locale
        .as_deref()
        .map(|l| rules::locale(l).ok_or(BAD))
        .transpose()?;
    let remove = input.remove_avatar.unwrap_or(false);
    if usize::from(remove)
        + usize::from(input.avatar_png.is_some())
        + usize::from(input.avatar_gif.is_some())
        > 1
    {
        return Err(BAD);
    }
    let image = match (input.avatar_png, input.avatar_gif) {
        (None, None) => None,
        (png, gif) => {
            auth.limit("avatar", &id.to_string()).await?;
            Some(reencode(png, gif).await?)
        }
    };
    let avatar = match (&image, remove) {
        (Some(image), _) => Avatar::Replace {
            png: &image.png,
            gif: image.gif.as_deref(),
        },
        (None, true) => Avatar::Remove,
        (None, false) => Avatar::Keep,
    };
    if name.is_some() || theme.is_some() || locale.is_some() || !matches!(avatar, Avatar::Keep) {
        let changes = Changes {
            name,
            theme,
            locale: locale.as_deref(),
            avatar,
        };
        if !store::update(&auth.pool, id, &changes)
            .await
            .map_err(internal)?
        {
            return Err(Status::NOT_FOUND);
        }
    }
    respond(&auth).await
}

/// Any signed-in user may see any avatar, as avatars appear in member lists,
/// authorship and activity. Anonymous requests are rejected by the extractor.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AvatarQuery {
    /// The content version in `avatar_path`; only busts caches.
    #[serde(rename = "v")]
    _version: Option<String>,
    /// The PNG still of an animated avatar: `1` (as `avatar_path`-based URLs use) or `true`.
    #[serde(default, deserialize_with = "flag")]
    pub(crate) still: bool,
}

/// `1`/`true` and `0`/`false`; anything else is a 400 like any bad query.
fn flag<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    match <std::borrow::Cow<'de, str> as serde::Deserialize>::deserialize(d)?.as_ref() {
        "1" | "true" => Ok(true),
        "0" | "false" => Ok(false),
        _ => Err(serde::de::Error::custom("expected 1 or true")),
    }
}

async fn avatar(
    auth: Authorized<Authenticated>,
    Path(id): Path<i64>,
    Query(q): Query<AvatarQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    auth.principal()?;
    let still = q.still;
    let image = store::avatar(&auth.pool, id, known_version(&headers, still), still)
        .await
        .map_err(internal)?
        .ok_or(Status::NOT_FOUND)?;
    image_response(image, still)
}

/// The version the client already holds (`If-None-Match`). The still has its own entity
/// tag (`<version>-s`), as its bytes may differ.
pub(crate) fn known_version(headers: &HeaderMap, still: bool) -> Option<&str> {
    let suffix = if still { "-s" } else { "" };
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().trim_start_matches("W/").trim_matches('"'))
        .and_then(|v| v.strip_suffix(suffix))
        .filter(|v| v.len() == 16 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// An avatar (user, project or group) as a response: the image or 304, with its entity
/// tag, private caching and the sandbox headers every served upload gets.
pub(crate) fn image_response(image: store::AvatarImage, still: bool) -> ApiResult<Response> {
    let suffix = if still { "-s" } else { "" };
    let etag =
        HeaderValue::from_str(&format!("\"{}{suffix}\"", image.version)).map_err(internal)?;
    let (kind, file) = if image.gif {
        ("image/gif", "inline; filename=\"avatar.gif\"")
    } else {
        ("image/png", "inline; filename=\"avatar.png\"")
    };
    let mut response = match image.bytes {
        Some(bytes) => (
            [
                (header::CONTENT_TYPE, HeaderValue::from_static(kind)),
                (header::CONTENT_DISPOSITION, HeaderValue::from_static(file)),
            ],
            bytes,
        )
            .into_response(),
        None => Status::NOT_MODIFIED.into_response(),
    };
    let h = response.headers_mut();
    h.insert(header::ETAG, etag);
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    Ok(response)
}

async fn change_email(
    auth: Authorized<Sudo>,
    Json(input): Json<api::EmailChange>,
) -> ApiResult<Status> {
    let id = auth.principal()?.user_id;
    let email = input.email.trim();
    if !bigit_mail::valid_email(email) {
        return Err(BAD);
    }
    auth.limit("email-change", &id.to_string()).await?;
    auth.limit("email-address", email).await?;
    let nonce = crypto::token().map_err(crypto_error)?;
    let token = master()
        .await?
        .email_token(nonce.expose_secret())
        .map_err(crypto_error)?;
    store::request_email(
        &auth.pool,
        id,
        email,
        &digest(token.expose_secret()),
        nonce.expose_secret(),
    )
    .await
    .map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

async fn confirm_email(
    auth: Authorized<Session>,
    Json(input): Json<api::EmailConfirmation>,
) -> ApiResult<Status> {
    let p = auth.principal()?;
    auth.limit("email-confirm", &p.user_id.to_string()).await?;
    if input.token.len() != 43 {
        return Err(Status::NOT_FOUND);
    }
    let key = master().await?;
    let outcome = store::confirm_email(
        &auth.pool,
        p.user_id,
        p.id,
        &digest(&input.token),
        |job, previous| key.seal_previous_address(job, previous).ok(),
    )
    .await;
    match outcome {
        Ok(Confirmation::Changed) => Ok(Status::NO_CONTENT),
        Ok(Confirmation::Invalid) => Err(Status::NOT_FOUND),
        Err(e) if bigit_db::namespaces::is_conflict(&e) => Err(Status::NOT_FOUND),
        Err(e) => Err(internal(e)),
    }
}

/// Change the password of the signed-in account. The current password is verified in
/// the request itself (the same Argon2id check as sign-in and sudo), which is the
/// re-authentication SECURITY.md §2 requires for this action. Wrong guesses count
/// towards the account soft-lock like failed sign-ins.
async fn change_password(
    auth: Authorized<Session>,
    Json(input): Json<api::ChangePassword>,
) -> ApiResult<Response> {
    let p = auth.principal()?;
    // The extractor already refuses mutations from these sessions; keep the
    // guarantee local to the handler as well.
    if p.impersonator_id.is_some() || p.enrollment_required {
        return Err(Status::FORBIDDEN);
    }
    let id = p.user_id;
    auth.limit("password-change", &id.to_string()).await?;
    let current = SecretString::from(input.current_password);
    let next = SecretString::from(input.new_password);
    if current.expose_secret().is_empty() || current.expose_secret().len() > 512 {
        return Err(Status::FORBIDDEN);
    }
    if next.expose_secret().len() > 512 {
        return Err(BAD);
    }
    // Locked or password-less accounts verify against a dummy hash and fail alike.
    let stored = db::password_hash(&auth.pool, id).await.map_err(internal)?;
    let verified = crypto::verify_password(current.clone(), stored.clone().map(SecretString::from))
        .await
        .map_err(crypto_error)?;
    let Some(previous) = stored.filter(|_| verified.valid) else {
        db::failed(&auth.pool, Some(id)).await.map_err(internal)?;
        return Err(Status::FORBIDDEN);
    };
    if next.expose_secret() == current.expose_secret() {
        return Err(BAD);
    }
    // Enforces 12–128 characters and the bundled breached-password list.
    let encoded = crypto::hash_password(next).await.map_err(crypto_error)?;
    let cookies = Cookies::fresh()?;
    if !db::change_password(
        &auth.pool,
        id,
        &previous,
        encoded.expose_secret(),
        &auth.new_session(&cookies),
    )
    .await
    .map_err(internal)?
    {
        // The password changed concurrently; the verified secret is no longer current.
        return Err(Status::FORBIDDEN);
    }
    Ok((cookies.headers, Status::NO_CONTENT).into_response())
}

#[derive(serde::Deserialize)]
struct Source {
    source_type: Option<String>,
    source_id: Option<i64>,
}

/// Parse an optional source and require that the user can read it (404 otherwise).
async fn source<'a, R>(
    auth: &Authorized<R>,
    kind: Option<&'a str>,
    id: Option<i64>,
) -> ApiResult<Option<(&'a str, i64)>> {
    match (kind, id) {
        (None, None) => Ok(None),
        (Some(kind @ ("group" | "project")), Some(id)) if id > 0 => {
            let viewer = auth.principal()?.user_id;
            crate::namespaces::readable(&auth.pool, viewer, kind, id).await?;
            Ok(Some((kind, id)))
        }
        _ => Err(BAD),
    }
}

async fn notifications(
    auth: Authorized<Session>,
    Query(query): Query<Source>,
) -> ApiResult<Json<api::Notifications>> {
    let id = auth.principal()?.user_id;
    let target = source(&auth, query.source_type.as_deref(), query.source_id).await?;
    let level = store::notification_level(&auth.pool, id, target)
        .await
        .map_err(internal)?;
    Ok(Json(api::Notifications {
        level,
        source_type: query.source_type,
        source_id: query.source_id,
    }))
}

async fn set_notifications(
    auth: Authorized<Session>,
    Json(input): Json<api::Notifications>,
) -> ApiResult<Json<api::Notifications>> {
    let id = auth.principal()?.user_id;
    if !store::LEVELS.contains(&input.level.as_str()) {
        return Err(BAD);
    }
    let target = source(&auth, input.source_type.as_deref(), input.source_id).await?;
    if target.is_none() && input.level == "global" {
        return Err(BAD);
    }
    let level = store::set_notification_level(&auth.pool, id, target, &input.level)
        .await
        .map_err(internal)?;
    Ok(Json(api::Notifications {
        level,
        source_type: input.source_type,
        source_id: input.source_id,
    }))
}

#[cfg(test)]
mod tests;

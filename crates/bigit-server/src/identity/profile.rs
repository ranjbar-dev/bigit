//! Personal profile: name and preferences, avatar, primary email change and
//! notification levels. Every handler goes through the identity policy extractor.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use bigit_core::profile as rules;
use bigit_db::profile::{self as store, Avatar, Changes, Confirmation};
use std::io::Cursor;

pub(super) fn register(mut router: Router) -> Router {
    router = api::update_profile(router, update);
    router = api::avatar(router, avatar);
    router = api::change_email(router, change_email);
    router = api::confirm_email(router, confirm_email);
    router = api::change_password(router, change_password);
    router = api::notifications(router, notifications);
    api::set_notifications(router, set_notifications)
}

const BAD: Status = Status::BAD_REQUEST;
pub(crate) const AVATAR_BYTES: usize = 512 * 1024;
pub(crate) const AVATAR_SIDE: u32 = 512;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Strictly validate an uploaded PNG and re-encode its pixels into a fresh file.
/// Only IHDR, IDAT and IEND survive, so metadata and ancillary chunks are dropped.
/// Declared dimensions are checked before any pixel data is inflated, and the
/// decoder allocation budget is capped, so compression bombs are rejected early.
pub(crate) fn reencode_avatar(input: &[u8]) -> Option<Vec<u8>> {
    if input.len() > AVATAR_BYTES
        || input.len() < 33
        || &input[..8] != PNG_SIGNATURE
        || &input[8..16] != b"\0\0\0\x0dIHDR"
    {
        return None;
    }
    let side = |at: usize| {
        input
            .get(at..at + 4)?
            .try_into()
            .ok()
            .map(u32::from_be_bytes)
    };
    let (width, height) = (side(16)?, side(20)?);
    if !(1..=AVATAR_SIDE).contains(&width) || !(1..=AVATAR_SIDE).contains(&height) {
        return None;
    }
    // Largest legitimate need: one 16-bit RGBA frame plus row buffers.
    let budget = (AVATAR_SIDE * AVATAR_SIDE * 8) as usize + (1 << 20);
    let mut decoder =
        png::Decoder::new_with_limits(Cursor::new(input), png::Limits { bytes: budget });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    if info.width != width || info.height != height || info.animation_control.is_some() {
        return None;
    }
    let size = reader.output_buffer_size()?;
    if size > (AVATAR_SIDE * AVATAR_SIDE * 4) as usize {
        return None;
    }
    let mut pixels = vec![0; size];
    let frame = reader.next_frame(&mut pixels).ok()?;
    reader.finish().ok()?;
    if frame.bit_depth != png::BitDepth::Eight || frame.width != width || frame.height != height {
        return None;
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(frame.color_type);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Balanced);
    let mut writer = encoder.write_header().ok()?;
    writer
        .write_image_data(pixels.get(..frame.buffer_size())?)
        .ok()?;
    writer.finish().ok()?;
    (out.len() <= AVATAR_BYTES).then_some(out)
}

fn decode_avatar(encoded: &str) -> Option<Vec<u8>> {
    if encoded.len() > AVATAR_BYTES.div_ceil(3) * 4 {
        return None;
    }
    reencode_avatar(&STANDARD.decode(encoded).ok()?)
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
    let png = match input.avatar_png {
        Some(_) if remove => return Err(BAD),
        Some(encoded) => {
            auth.limit("avatar", &id.to_string()).await?;
            let png = tokio::task::spawn_blocking(move || decode_avatar(&encoded))
                .await
                .map_err(internal)?;
            Some(png.ok_or(BAD)?)
        }
        None => None,
    };
    let avatar = match (&png, remove) {
        (Some(png), _) => Avatar::Replace(png),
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
async fn avatar(
    auth: Authorized<Authenticated>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    auth.principal()?;
    let known = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().trim_start_matches("W/").trim_matches('"'))
        .filter(|v| v.len() == 16 && v.bytes().all(|b| b.is_ascii_hexdigit()));
    let image = store::avatar(&auth.pool, id, known)
        .await
        .map_err(internal)?
        .ok_or(Status::NOT_FOUND)?;
    let etag = HeaderValue::from_str(&format!("\"{}\"", image.version)).map_err(internal)?;
    let mut response = match image.png {
        Some(png) => (
            [
                (header::CONTENT_TYPE, HeaderValue::from_static("image/png")),
                (
                    header::CONTENT_DISPOSITION,
                    HeaderValue::from_static("inline; filename=\"avatar.png\""),
                ),
            ],
            png,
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
    auth: Authorized<Authenticated>,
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
    auth: Authorized<Authenticated>,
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
    auth: Authorized<Authenticated>,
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
    auth: Authorized<Authenticated>,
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

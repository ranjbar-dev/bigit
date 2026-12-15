use super::*;
use crate::identity::tests::{TestSession, signed_in};
use axum::{
    Extension,
    body::{Body, to_bytes},
    http::Request,
};
use serde_json::{Value, json};
use std::io::Cursor;
use tower::ServiceExt;

async fn call(
    pool: &PgPool,
    method: &str,
    uri: &str,
    session: Option<&TestSession>,
    body: Value,
    extra: &[(&str, &str)],
) -> Response {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header("origin", bigit_mail::origin())
        .header("content-type", "application/json");
    if let Some(s) = session {
        req = req
            .header("cookie", &s.cookie)
            .header("x-csrf-token", &s.csrf);
    }
    for (k, v) in extra {
        req = req.header(*k, *v);
    }
    crate::routes::app()
        .layer(Extension(pool.clone()))
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
}

async fn api(
    pool: &PgPool,
    method: &str,
    path: &str,
    s: Option<&TestSession>,
    body: Value,
) -> Response {
    call(pool, method, &format!("/api/v1{path}"), s, body, &[]).await
}

async fn bytes(resp: Response) -> Vec<u8> {
    to_bytes(resp.into_body(), 4 << 20).await.unwrap().to_vec()
}

async fn ok(resp: Response) -> Value {
    assert_eq!(resp.status(), 200);
    serde_json::from_slice(&bytes(resp).await).unwrap()
}

fn image(width: u32, height: u32, color: png::ColorType, text: bool) -> Vec<u8> {
    let channels = match color {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        png::ColorType::GrayscaleAlpha => 2,
        _ => 1,
    };
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    if color == png::ColorType::Indexed {
        encoder.set_palette(vec![0, 0, 0, 255, 0, 0]);
        encoder.set_trns(vec![0, 255]);
    }
    if text {
        encoder
            .add_text_chunk("Comment".into(), "secret-metadata".into())
            .unwrap();
        encoder
            .add_ztxt_chunk("Author".into(), "hidden-author".into())
            .unwrap();
    }
    let mut writer = encoder.write_header().unwrap();
    let data: Vec<u8> = (0..width * height * channels)
        .map(|i| {
            if color == png::ColorType::Indexed {
                (i % 2) as u8
            } else {
                (i % 251) as u8
            }
        })
        .collect();
    writer.write_image_data(&data).unwrap();
    writer.finish().unwrap();
    out
}

/// A tiny file whose header claims an enormous canvas.
fn dimension_bomb() -> Vec<u8> {
    let mut bytes = image(1, 1, png::ColorType::Rgba, false);
    bytes[16..20].copy_from_slice(&100_000u32.to_be_bytes());
    bytes[20..24].copy_from_slice(&100_000u32.to_be_bytes());
    let crc = crc32fast::hash(&bytes[12..29]);
    bytes[29..33].copy_from_slice(&crc.to_be_bytes());
    bytes
}

fn decode(bytes: &[u8]) -> (png::OutputInfo, Vec<u8>, usize) {
    let decoder = png::Decoder::new(Cursor::new(bytes));
    let mut reader = decoder.read_info().unwrap();
    let chunks = reader.info().uncompressed_latin1_text.len()
        + reader.info().compressed_latin1_text.len()
        + reader.info().utf8_text.len();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    (info, buf, chunks)
}

#[test]
fn avatars_are_reencoded_without_metadata() {
    let original = image(16, 8, png::ColorType::Rgba, true);
    assert!(original.windows(4).any(|w| w == b"tEXt"));
    let clean = reencode_avatar(&original).unwrap();
    for marker in [
        &b"tEXt"[..],
        b"zTXt",
        b"iTXt",
        b"secret-metadata",
        b"hidden-author",
    ] {
        assert!(!clean.windows(marker.len()).any(|w| w == marker));
    }
    let (a, pixels_a, _) = decode(&original);
    let (b, pixels_b, chunks) = decode(&clean);
    assert_eq!(
        (b.width, b.height, b.color_type),
        (a.width, a.height, a.color_type)
    );
    assert_eq!(pixels_a, pixels_b);
    assert_eq!(chunks, 0);
    // Palette with transparency is expanded to 8-bit RGBA.
    let indexed = reencode_avatar(&image(4, 4, png::ColorType::Indexed, false)).unwrap();
    assert_eq!(decode(&indexed).0.color_type, png::ColorType::Rgba);
    for (w, h) in [(512, 1), (1, 512)] {
        assert!(reencode_avatar(&image(w, h, png::ColorType::Grayscale, false)).is_some());
    }
    for bad in [
        image(513, 1, png::ColorType::Grayscale, false),
        image(1, 513, png::ColorType::Grayscale, false),
        dimension_bomb(),
        b"GIF89a\x01\x00\x01\x00".to_vec(),
        original[..original.len() - 20].to_vec(),
        vec![],
    ] {
        assert!(reencode_avatar(&bad).is_none());
    }
    let mut oversize = original.clone();
    oversize.resize(AVATAR_BYTES + 1, 0);
    assert!(reencode_avatar(&oversize).is_none());
    assert!(decode_avatar("not base64!").is_none());
}

async fn create_group(pool: &PgPool, owner: &TestSession, path: &str) -> i64 {
    ok(api(
        pool,
        "POST",
        "/groups",
        Some(owner),
        json!({"name":path,"path":path}),
    )
    .await)
    .await["id"]
        .as_i64()
        .unwrap()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn anonymous_and_policy(pool: PgPool) {
    let _ = KEY.set(MasterKey::generate().unwrap());
    let plain = signed_in(&pool, false, false).await;
    for (method, path, status) in [
        ("PATCH", "/api/v1/user", 401),
        ("GET", "/-/avatars/1", 401),
        ("POST", "/api/v1/user/email", 401),
        ("POST", "/api/v1/user/email/confirm", 401),
        ("GET", "/api/v1/user/notification_settings", 401),
        ("PUT", "/api/v1/user/notification_settings", 401),
        ("PUT", "/api/v1/user/password", 401),
    ] {
        let resp = call(&pool, method, path, None, json!({}), &[]).await;
        assert_eq!(resp.status().as_u16(), status, "{method} {path}");
    }
    // Email change is a sudo action; the lowest allowed session is a fresh re-authentication.
    let body = json!({"email":"elsewhere@example.test"});
    assert_eq!(
        api(&pool, "POST", "/user/email", Some(&plain), body)
            .await
            .status(),
        403
    );
    // Cross-site mutations are refused before reaching the handler.
    let resp = Request::builder()
        .method("PATCH")
        .uri("/api/v1/user")
        .header("origin", "https://evil.example")
        .header("cookie", &plain.cookie)
        .header("x-csrf-token", &plain.csrf)
        .header("content-type", "application/json")
        .body(Body::from(json!({"name":"Mallory"}).to_string()))
        .unwrap();
    let resp = crate::routes::app()
        .layer(Extension(pool.clone()))
        .oneshot(resp)
        .await
        .unwrap();
    assert_eq!(resp.status(), 403);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn profile_round_trip(pool: PgPool) {
    let me = signed_in(&pool, false, false).await;
    let other = signed_in(&pool, false, false).await;
    let before = ok(api(&pool, "GET", "/user", Some(&me), json!({})).await).await;
    assert_eq!(before["theme"], "system");
    assert_eq!(before["locale"], "en");
    assert_eq!(before["avatar_path"], Value::Null);
    let after = ok(api(
        &pool,
        "PATCH",
        "/user",
        Some(&me),
        json!({"name":"  Ada Lovelace ","theme":"dark","locale":"en-gb"}),
    )
    .await)
    .await;
    assert_eq!(after["name"], "Ada Lovelace");
    assert_eq!(after["theme"], "dark");
    assert_eq!(after["locale"], "en-GB");
    let current = ok(api(&pool, "GET", "/user", Some(&me), json!({})).await).await;
    assert_eq!(current, after);
    for body in [
        json!({"name":""}),
        json!({"name":"x".repeat(129)}),
        json!({"name":"bad\u{7}name"}),
        json!({"theme":"solarized"}),
        json!({"locale":"en_US"}),
        json!({"locale":"x".repeat(80)}),
        json!({"avatar_png":"AAAA","remove_avatar":true}),
    ] {
        assert_eq!(
            api(&pool, "PATCH", "/user", Some(&me), body.clone())
                .await
                .status(),
            400,
            "{body}"
        );
    }
    // Other users are untouched by my update.
    let theirs = ok(api(&pool, "GET", "/user", Some(&other), json!({})).await).await;
    assert_eq!(theirs["theme"], "system");
    let audited = sqlx::query_scalar!(
        "SELECT count(*) FROM audit_events WHERE actor_id=$1 AND action='profile.update'",
        me.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audited, Some(1));
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn avatar_upload_and_serving(pool: PgPool) {
    let me = signed_in(&pool, false, false).await;
    let viewer = signed_in(&pool, false, false).await;
    let original = image(32, 32, png::ColorType::Rgba, true);
    let user = ok(api(
        &pool,
        "PATCH",
        "/user",
        Some(&me),
        json!({"avatar_png": STANDARD.encode(&original)}),
    )
    .await)
    .await;
    let path = user["avatar_path"].as_str().unwrap().to_owned();
    assert!(path.starts_with(&format!("/-/avatars/{}?v=", me.user_id)));
    // Any signed-in user can display it (member lists); anonymous cannot.
    for session in [&me, &viewer] {
        let resp = call(&pool, "GET", &path, Some(session), Value::Null, &[]).await;
        assert_eq!(resp.status(), 200);
        let h = resp.headers();
        assert_eq!(h[header::CONTENT_TYPE], "image/png");
        assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(
            h[header::CONTENT_SECURITY_POLICY],
            "default-src 'none'; sandbox"
        );
        assert_eq!(h[header::CACHE_CONTROL], "private, max-age=3600");
        let etag = h[header::ETAG].to_str().unwrap().to_owned();
        let body = bytes(resp).await;
        assert!(!body.windows(4).any(|w| w == b"tEXt" || w == b"zTXt"));
        assert_eq!(decode(&body).1, decode(&original).1);
        let cached = call(
            &pool,
            "GET",
            &path,
            Some(session),
            Value::Null,
            &[("if-none-match", etag.as_str())],
        )
        .await;
        assert_eq!(cached.status(), 304);
        assert!(bytes(cached).await.is_empty());
    }
    assert_eq!(
        call(&pool, "GET", &path, None, Value::Null, &[])
            .await
            .status(),
        401
    );
    let missing = format!("/-/avatars/{}", viewer.user_id);
    assert_eq!(
        call(&pool, "GET", &missing, Some(&me), Value::Null, &[])
            .await
            .status(),
        404
    );
    let mut oversize = original.clone();
    oversize.resize(AVATAR_BYTES + 1, 7);
    for bad in [
        STANDARD.encode(&oversize),
        STANDARD.encode(b"\xff\xd8\xff\xe0 JFIF not a png"),
        STANDARD.encode(dimension_bomb()),
        STANDARD.encode(image(600, 10, png::ColorType::Grayscale, false)),
        "%%% not base64".to_owned(),
    ] {
        assert_eq!(
            api(
                &pool,
                "PATCH",
                "/user",
                Some(&me),
                json!({"avatar_png": bad})
            )
            .await
            .status(),
            400
        );
    }
    // A rejected upload keeps the previous avatar.
    assert_eq!(
        call(&pool, "GET", &path, Some(&me), Value::Null, &[])
            .await
            .status(),
        200
    );
    let removed = ok(api(
        &pool,
        "PATCH",
        "/user",
        Some(&me),
        json!({"remove_avatar":true}),
    )
    .await)
    .await;
    assert_eq!(removed["avatar_path"], Value::Null);
    assert_eq!(
        call(&pool, "GET", &path, Some(&me), Value::Null, &[])
            .await
            .status(),
        404
    );
}

/// A looping GIF of `frames` solid frames with a comment extension (metadata to strip).
fn animated_gif(w: u16, h: u16, frames: usize, delay: u16) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut e = gif::Encoder::new(&mut out, w, h, &[]).unwrap();
        e.set_repeat(gif::Repeat::Infinite).unwrap();
        for i in 0..frames {
            let shade = (i * 41 % 256) as u8;
            let mut rgba: Vec<u8> = (0..usize::from(w) * usize::from(h))
                .flat_map(|_| [shade, 90, 255 - shade, 255])
                .collect();
            let mut f = gif::Frame::from_rgba_speed(w, h, &mut rgba, 30);
            f.delay = delay;
            e.write_frame(&f).unwrap();
        }
    }
    // A comment extension right after the logical screen and its global palette (the
    // encoder writes a two-entry one even when given none).
    let at = 13
        + if out[10] & 0x80 != 0 {
            3 << ((out[10] & 7) + 1)
        } else {
            0
        };
    let mut tagged = out[..at].to_vec();
    tagged.extend_from_slice(b"\x21\xfe\x10secret-metadata!\x00");
    tagged.extend_from_slice(&out[at..]);
    tagged
}

fn gif_frames(bytes: &[u8]) -> Vec<u16> {
    let mut o = gif::DecodeOptions::new();
    o.set_color_output(gif::ColorOutput::RGBA);
    let mut d = o.read_info(bytes).unwrap();
    let mut delays = vec![];
    while let Some(f) = d.read_next_frame().unwrap() {
        delays.push(f.delay);
    }
    delays
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn animated_avatar_upload_and_serving(pool: PgPool) {
    let me = signed_in(&pool, false, false).await;
    let viewer = signed_in(&pool, false, false).await;
    let original = animated_gif(24, 24, 4, 1);
    assert!(original.windows(15).any(|w| w == b"secret-metadata"));
    let user = ok(api(
        &pool,
        "PATCH",
        "/user",
        Some(&me),
        json!({"avatar_gif": STANDARD.encode(&original)}),
    )
    .await)
    .await;
    let path = user["avatar_path"].as_str().unwrap().to_owned();
    assert!(path.starts_with(&format!("/-/avatars/{}?v=", me.user_id)));
    let resp = call(&pool, "GET", &path, Some(&viewer), Value::Null, &[]).await;
    assert_eq!(resp.status(), 200);
    let h = resp.headers();
    assert_eq!(h[header::CONTENT_TYPE], "image/gif");
    assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(
        h[header::CONTENT_SECURITY_POLICY],
        "default-src 'none'; sandbox"
    );
    assert_eq!(h[header::CACHE_CONTROL], "private, max-age=3600");
    let etag = h[header::ETAG].to_str().unwrap().to_owned();
    let body = bytes(resp).await;
    // Re-encoded by the server: frames and (clamped) delays kept, metadata gone.
    assert_ne!(body, original);
    assert!(!body.windows(15).any(|w| w == b"secret-metadata"));
    assert_eq!(gif_frames(&body), vec![2, 2, 2, 2]);
    // The still is the first frame as a PNG, with its own entity tag.
    let still = format!("{path}&still=1");
    let resp = call(&pool, "GET", &still, Some(&viewer), Value::Null, &[]).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/png");
    let still_tag = resp.headers()[header::ETAG].to_str().unwrap().to_owned();
    assert_ne!(still_tag, etag);
    for (query, status) in [("still=true", 200), ("still=0", 200), ("still=yes", 400)] {
        let uri = format!("{path}&{query}");
        let resp = call(&pool, "GET", &uri, Some(&viewer), Value::Null, &[]).await;
        assert_eq!(resp.status(), status, "{query}");
    }
    assert_eq!(decode(&bytes(resp).await).0.width, 24);
    for (uri, tag) in [(&path, &etag), (&still, &still_tag)] {
        let cached = call(
            &pool,
            "GET",
            uri,
            Some(&viewer),
            Value::Null,
            &[("if-none-match", tag.as_str())],
        )
        .await;
        assert_eq!(cached.status(), 304, "{uri}");
    }
    // The animation's tag does not validate the still, and the reverse.
    let crossed = call(
        &pool,
        "GET",
        &still,
        Some(&viewer),
        Value::Null,
        &[("if-none-match", etag.as_str())],
    )
    .await;
    assert_eq!(crossed.status(), 200);
    // A PNG avatar's still is the same PNG.
    let single = ok(api(
        &pool,
        "PATCH",
        "/user",
        Some(&me),
        json!({"avatar_gif": STANDARD.encode(animated_gif(8, 8, 1, 10))}),
    )
    .await)
    .await;
    let single = single["avatar_path"].as_str().unwrap().to_owned();
    assert_ne!(single, path);
    let resp = call(&pool, "GET", &single, Some(&viewer), Value::Null, &[]).await;
    assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/png");
    // Limits: 413 above the encoded size, 400 for everything else refused.
    let mut huge = animated_gif(8, 8, 2, 10);
    huge.resize(bigit_core::avatar::GIF_BYTES + 1, 0);
    let refused = [
        (json!({"avatar_gif": STANDARD.encode(&huge)}), 413),
        (
            json!({"avatar_gif": STANDARD.encode(animated_gif(600, 8, 2, 10))}),
            400,
        ),
        (
            json!({"avatar_gif": STANDARD.encode(animated_gif(2, 2, 121, 2))}),
            400,
        ),
        (
            json!({"avatar_gif": STANDARD.encode(animated_gif(2, 2, 3, 3000))}),
            400,
        ),
        (
            json!({"avatar_gif": STANDARD.encode(&original[..original.len() - 3])}),
            400,
        ),
        (
            json!({"avatar_gif": STANDARD.encode([&original[..], b"trailing"].concat())}),
            400,
        ),
        (
            json!({"avatar_gif": STANDARD.encode(image(8, 8, png::ColorType::Rgba, false))}),
            400,
        ),
        (json!({"avatar_gif": "%%% not base64"}), 400),
        // At most one of avatar_png, avatar_gif and remove_avatar.
        (
            json!({"avatar_gif": STANDARD.encode(&original), "remove_avatar": true}),
            400,
        ),
        (
            json!({"avatar_gif": STANDARD.encode(&original), "avatar_png": STANDARD.encode(image(8, 8, png::ColorType::Rgba, false))}),
            400,
        ),
    ];
    // Uploads share the STRICT bucket (10 per 15 minutes); start the limit checks afresh.
    sqlx::query!("DELETE FROM rate_limit_buckets")
        .execute(&pool)
        .await
        .unwrap();
    for (body, status) in refused {
        assert_eq!(
            api(&pool, "PATCH", "/user", Some(&me), body).await.status(),
            status
        );
    }
    // Nobody else changes my avatar: anonymous is refused, and another user's PATCH
    // only ever changes their own account.
    assert_eq!(
        call(
            &pool,
            "PATCH",
            "/api/v1/user",
            None,
            json!({"avatar_gif": STANDARD.encode(&original)}),
            &[]
        )
        .await
        .status(),
        401
    );
    let theirs = ok(api(
        &pool,
        "PATCH",
        "/user",
        Some(&viewer),
        json!({"avatar_gif": STANDARD.encode(&original)}),
    )
    .await)
    .await;
    assert!(
        theirs["avatar_path"]
            .as_str()
            .unwrap()
            .starts_with(&format!("/-/avatars/{}?", viewer.user_id))
    );
    let mine = call(&pool, "GET", &single, Some(&me), Value::Null, &[]).await;
    assert_eq!(mine.status(), 200);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn impersonation_cannot_change_the_avatar(pool: PgPool) {
    let admin = signed_in(&pool, true, true).await;
    let target = signed_in(&pool, false, false).await;
    let resp = api(
        &pool,
        "POST",
        &format!("/admin/users/{}/impersonate", target.user_id),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(resp.status(), 204);
    let session = crate::identity::tests::cookies(&resp, target.user_id);
    let body = json!({"avatar_gif": STANDARD.encode(animated_gif(8, 8, 2, 10))});
    assert_eq!(
        api(&pool, "PATCH", "/user", Some(&session), body)
            .await
            .status(),
        403
    );
    assert_eq!(
        db::account(&pool, target.user_id)
            .await
            .unwrap()
            .avatar_path,
        None
    );
}

async fn pending_nonce(pool: &PgPool, user: i64) -> Option<String> {
    sqlx::query_scalar!(
        "SELECT payload->>'nonce' FROM jobs WHERE payload->>'event'='confirm_email'
        AND (payload->>'user_id')::bigint=$1 ORDER BY id DESC LIMIT 1",
        user
    )
    .fetch_one(pool)
    .await
    .ok()
    .flatten()
}

async fn token_for(pool: &PgPool, user: i64) -> String {
    let nonce = pending_nonce(pool, user).await.unwrap();
    master()
        .await
        .unwrap()
        .email_token(&nonce)
        .unwrap()
        .expose_secret()
        .to_owned()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn email_change_flow(pool: PgPool) {
    let _ = KEY.set(MasterKey::generate().unwrap());
    let me = signed_in(&pool, false, true).await;
    let intruder = signed_in(&pool, false, true).await;
    let old = db::account(&pool, me.user_id).await.unwrap().email;
    // A second session of mine that must be signed out by the change.
    let second = signed_in(&pool, false, false).await;
    sqlx::query!(
        "UPDATE sessions SET user_id=$1 WHERE user_id=$2",
        me.user_id,
        second.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    let second = TestSession {
        user_id: me.user_id,
        ..second
    };
    for email in ["not-an-address", "a@b.test\r\nBcc: x@y.test", ""] {
        assert_eq!(
            api(
                &pool,
                "POST",
                "/user/email",
                Some(&me),
                json!({"email":email})
            )
            .await
            .status(),
            400
        );
    }
    let next = "renamed@example.test";
    assert_eq!(
        api(
            &pool,
            "POST",
            "/user/email",
            Some(&me),
            json!({"email":next})
        )
        .await
        .status(),
        204
    );
    let payload = sqlx::query_scalar!(
        "SELECT payload FROM jobs WHERE payload->>'event'='confirm_email' ORDER BY id DESC LIMIT 1"
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(payload.as_object().unwrap().len(), 3);
    let token = token_for(&pool, me.user_id).await;
    assert!(!payload.to_string().contains(&token));
    let key = master().await.unwrap();
    assert_eq!(
        bigit_db::profile::destination(&pool, me.user_id, &digest(&token))
            .await
            .unwrap()
            .as_deref(),
        Some(next)
    );
    // Only the requesting account can confirm; a stranger's session sees nothing.
    let confirm = json!({"token": token});
    assert_eq!(
        api(
            &pool,
            "POST",
            "/user/email/confirm",
            Some(&intruder),
            confirm.clone()
        )
        .await
        .status(),
        404
    );
    assert_eq!(
        api(&pool, "POST", "/user/email/confirm", None, confirm.clone())
            .await
            .status(),
        401
    );
    assert_eq!(
        api(
            &pool,
            "POST",
            "/user/email/confirm",
            Some(&me),
            json!({"token":"short"})
        )
        .await
        .status(),
        404
    );
    assert_eq!(
        api(
            &pool,
            "POST",
            "/user/email/confirm",
            Some(&me),
            confirm.clone()
        )
        .await
        .status(),
        204
    );
    let row = sqlx::query!(
        r#"SELECT email::text AS "email!", email_verified_at IS NOT NULL AS "verified!" FROM users WHERE id=$1"#,
        me.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((row.email.as_str(), row.verified), (next, true));
    let emails = sqlx::query_scalar!(
        r#"SELECT email::text AS "email!" FROM user_emails WHERE user_id=$1 AND verified_at IS NOT NULL ORDER BY email"#,
        me.user_id
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(emails.contains(&next.to_owned()) && emails.contains(&old));
    // Single use; the current session survives, the other one is revoked.
    assert_eq!(
        api(&pool, "POST", "/user/email/confirm", Some(&me), confirm)
            .await
            .status(),
        404
    );
    assert_eq!(
        api(&pool, "GET", "/user", Some(&me), json!({}))
            .await
            .status(),
        200
    );
    assert_eq!(
        api(&pool, "GET", "/user", Some(&second), json!({}))
            .await
            .status(),
        401
    );
    // The previous address is told, sealed in the queue and bound to the job id.
    let notice = sqlx::query!(
        "SELECT id,payload FROM jobs WHERE payload->>'event'='email_changed' AND (payload->>'user_id')::bigint=$1",
        me.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!notice.payload.to_string().contains(&old));
    let sealed = notice.payload["recipient"].as_str().unwrap();
    assert_eq!(
        key.previous_address(notice.id, sealed)
            .unwrap()
            .expose_secret(),
        old
    );
    assert!(key.previous_address(notice.id + 1, sealed).is_err());
    let audited = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM audit_events WHERE entity_id=$1 AND action IN ('email.change','email.change_requested')"#,
        me.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audited, 2);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn email_change_rejections(pool: PgPool) {
    let _ = KEY.set(MasterKey::generate().unwrap());
    let me = signed_in(&pool, false, true).await;
    let other = signed_in(&pool, false, true).await;
    let taken = db::account(&pool, other.user_id).await.unwrap().email;
    let jobs = || async {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM jobs WHERE payload->>'event'='confirm_email'"#
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    // Taken (in any case): the same 204, but nothing is stored or sent.
    for email in [taken.clone(), taken.to_uppercase()] {
        assert_eq!(
            api(
                &pool,
                "POST",
                "/user/email",
                Some(&me),
                json!({"email":email})
            )
            .await
            .status(),
            204
        );
    }
    assert_eq!(jobs().await, 0);
    let pending = || async {
        sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM email_changes"#)
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    assert_eq!(pending().await, 0);
    // Expired.
    api(
        &pool,
        "POST",
        "/user/email",
        Some(&me),
        json!({"email":"later@example.test"}),
    )
    .await;
    let token = token_for(&pool, me.user_id).await;
    sqlx::query!("UPDATE email_changes SET expires_at=now()-interval '1 second'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        api(
            &pool,
            "POST",
            "/user/email/confirm",
            Some(&me),
            json!({"token":token})
        )
        .await
        .status(),
        404
    );
    // A newer request replaces the older one.
    api(
        &pool,
        "POST",
        "/user/email",
        Some(&me),
        json!({"email":"first@example.test"}),
    )
    .await;
    let first = token_for(&pool, me.user_id).await;
    api(
        &pool,
        "POST",
        "/user/email",
        Some(&me),
        json!({"email":"second@example.test"}),
    )
    .await;
    let second = token_for(&pool, me.user_id).await;
    assert_eq!(pending().await, 1);
    assert_eq!(
        api(
            &pool,
            "POST",
            "/user/email/confirm",
            Some(&me),
            json!({"token":first})
        )
        .await
        .status(),
        404
    );
    // Someone else claims the address before confirmation.
    sqlx::query!(
        "UPDATE users SET email='second@example.test' WHERE id=$1",
        other.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        api(
            &pool,
            "POST",
            "/user/email/confirm",
            Some(&me),
            json!({"token":second})
        )
        .await
        .status(),
        404
    );
    assert_ne!(
        db::account(&pool, me.user_id).await.unwrap().email,
        "second@example.test"
    );
    assert_eq!(pending().await, 0);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn notification_settings(pool: PgPool) {
    let me = signed_in(&pool, false, false).await;
    let guest = signed_in(&pool, false, false).await;
    let outsider = signed_in(&pool, false, false).await;
    let path = "/user/notification_settings";
    let get = |s: &TestSession, query: &str| {
        let uri = format!("{path}{query}");
        let pool = pool.clone();
        let s = TestSession {
            user_id: s.user_id,
            cookie: s.cookie.clone(),
            csrf: s.csrf.clone(),
        };
        async move { api(&pool, "GET", &uri, Some(&s), Value::Null).await }
    };
    assert_eq!(ok(get(&me, "").await).await["level"], "participating");
    let set = ok(api(&pool, "PUT", path, Some(&me), json!({"level":"watch"})).await).await;
    assert_eq!(
        set,
        json!({"level":"watch","source_type":null,"source_id":null})
    );
    assert_eq!(ok(get(&me, "").await).await["level"], "watch");
    assert_eq!(ok(get(&outsider, "").await).await["level"], "participating");
    for body in [
        json!({"level":"global"}),
        json!({"level":"loud"}),
        json!({"level":"watch","source_type":"group"}),
        json!({"level":"watch","source_id":1}),
        json!({"level":"watch","source_type":"user","source_id":1}),
        json!({"level":"watch","source_type":"group","source_id":0}),
    ] {
        assert_eq!(
            api(&pool, "PUT", path, Some(&me), body.clone())
                .await
                .status(),
            400,
            "{body}"
        );
    }
    assert_eq!(get(&me, "?source_type=group").await.status(), 400);
    let group = create_group(&pool, &me, "alerts").await;
    let query = format!("?source_type=group&source_id={group}");
    assert_eq!(ok(get(&me, &query).await).await["level"], "global");
    let body = json!({"level":"disabled","source_type":"group","source_id":group});
    assert_eq!(
        ok(api(&pool, "PUT", path, Some(&me), body.clone()).await).await,
        body
    );
    assert_eq!(ok(get(&me, &query).await).await["level"], "disabled");
    let inherit = json!({"level":"global","source_type":"group","source_id":group});
    assert_eq!(
        ok(api(&pool, "PUT", path, Some(&me), inherit).await).await["level"],
        "global"
    );
    // Hidden or missing sources are indistinguishable.
    for query in [
        query.clone(),
        "?source_type=group&source_id=999999".into(),
        "?source_type=project&source_id=999999".into(),
    ] {
        assert_eq!(get(&outsider, &query).await.status(), 404, "{query}");
    }
    let body = json!({"level":"watch","source_type":"group","source_id":group});
    assert_eq!(
        api(&pool, "PUT", path, Some(&outsider), body.clone())
            .await
            .status(),
        404
    );
    // The lowest role that can read the group (Guest) may set its level.
    sqlx::query!(
        "INSERT INTO members(user_id,source_type,source_id,access_level) VALUES($1,'group',$2,10)",
        guest.user_id,
        group
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        ok(api(&pool, "PUT", path, Some(&guest), body).await).await["level"],
        "watch"
    );
    assert_eq!(ok(get(&me, &query).await).await["level"], "global");
}

/// Give a test account a password and return it.
async fn with_password(pool: &PgPool, user: i64) -> SecretString {
    let password = crypto::token().unwrap();
    let hash = crypto::hash_password(password.clone()).await.unwrap();
    sqlx::query!(
        "UPDATE users SET password_hash=$2,email_verified_at=now() WHERE id=$1",
        user,
        hash.expose_secret()
    )
    .execute(pool)
    .await
    .unwrap();
    password
}

/// A further session for `owner`, as if signed in on another device.
async fn second_session(pool: &PgPool, owner: i64) -> TestSession {
    let other = signed_in(pool, false, false).await;
    sqlx::query!(
        "UPDATE sessions SET user_id=$1 WHERE user_id=$2",
        owner,
        other.user_id
    )
    .execute(pool)
    .await
    .unwrap();
    TestSession {
        user_id: owner,
        ..other
    }
}

fn change(current: &str, new: &str) -> Value {
    json!({"current_password":current,"new_password":new})
}

async fn sign_in(pool: &PgPool, login: &str, password: &str) -> u16 {
    api(
        pool,
        "POST",
        "/auth/login",
        None,
        json!({"login":login,"password":password}),
    )
    .await
    .status()
    .as_u16()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn password_change_rejections(pool: PgPool) {
    let _argon = crate::identity::tests::argon_serial().await;
    let me = signed_in(&pool, false, false).await;
    let password = with_password(&pool, me.user_id).await;
    let current = password.expose_secret();
    let fresh = crypto::token().unwrap();
    // Anonymous callers are told to authenticate; cross-site calls are refused.
    assert_eq!(
        api(
            &pool,
            "PUT",
            "/user/password",
            None,
            change(current, fresh.expose_secret())
        )
        .await
        .status(),
        401
    );
    let forged = Request::builder()
        .method("PUT")
        .uri("/api/v1/user/password")
        .header("origin", "https://evil.example")
        .header("cookie", &me.cookie)
        .header("x-csrf-token", &me.csrf)
        .header("content-type", "application/json")
        .body(Body::from(
            change(current, fresh.expose_secret()).to_string(),
        ))
        .unwrap();
    let forged = crate::routes::app()
        .layer(Extension(pool.clone()))
        .oneshot(forged)
        .await
        .unwrap();
    assert_eq!(forged.status(), 403);
    // A missing CSRF header is refused too.
    let no_csrf = TestSession {
        user_id: me.user_id,
        cookie: me.cookie.clone(),
        csrf: "forged".into(),
    };
    assert_eq!(
        api(
            &pool,
            "PUT",
            "/user/password",
            Some(&no_csrf),
            change(current, fresh.expose_secret())
        )
        .await
        .status(),
        403
    );
    // A wrong current password is refused and counts as a failed authentication.
    let wrong = crypto::token().unwrap();
    for body in [
        change(wrong.expose_secret(), fresh.expose_secret()),
        change("", fresh.expose_secret()),
        change(&"x".repeat(513), fresh.expose_secret()),
    ] {
        assert_eq!(
            api(&pool, "PUT", "/user/password", Some(&me), body)
                .await
                .status(),
            403
        );
    }
    let failures = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM audit_events WHERE action='auth.failure' AND entity_id=$1"#,
        me.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(failures, 1);
    // Policy: length, breached list, unchanged, oversized.
    for next in [
        "short-pass1".to_owned(),
        "x".repeat(129),
        "x".repeat(513),
        "123456789012".to_owned(),
        "passwordpassword".to_owned(),
        current.to_owned(),
    ] {
        assert_eq!(
            api(
                &pool,
                "PUT",
                "/user/password",
                Some(&me),
                change(current, &next)
            )
            .await
            .status(),
            400,
            "{} characters",
            next.len()
        );
    }
    // Unknown fields are rejected rather than ignored.
    let extra =
        json!({"current_password":current,"new_password":fresh.expose_secret(),"user_id":1});
    assert_eq!(
        api(&pool, "PUT", "/user/password", Some(&me), extra)
            .await
            .status()
            .as_u16(),
        422
    );
    // Nothing changed: the original password still signs in, the session is intact.
    let username = db::account(&pool, me.user_id).await.unwrap().username;
    assert_eq!(sign_in(&pool, &username, current).await, 200);
    assert_eq!(
        api(&pool, "GET", "/user", Some(&me), Value::Null)
            .await
            .status(),
        200
    );
    let changed = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM audit_events WHERE action='password.change'"#
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(changed, 0);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn password_change_rotates_and_revokes(pool: PgPool) {
    let _argon = crate::identity::tests::argon_serial().await;
    let me = signed_in(&pool, false, false).await;
    let bystander = signed_in(&pool, false, false).await;
    let password = with_password(&pool, me.user_id).await;
    let other_device = second_session(&pool, me.user_id).await;
    let username = db::account(&pool, me.user_id).await.unwrap().username;
    sqlx::query!(
        "INSERT INTO password_resets(user_id,token_hash,expires_at) VALUES($1,$2,now()+interval '30 minutes')",
        me.user_id,
        &digest("pending-reset")[..]
    )
    .execute(&pool)
    .await
    .unwrap();
    let before = sqlx::query!(
        r#"SELECT id,expires_at::text AS "expires_at!" FROM sessions WHERE user_id=$1 AND token_hash=$2"#,
        me.user_id,
        &digest(me.cookie.split(['=', ';']).nth(1).unwrap())[..]
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let next = crypto::token().unwrap();
    let resp = api(
        &pool,
        "PUT",
        "/user/password",
        Some(&me),
        change(password.expose_secret(), next.expose_secret()),
    )
    .await;
    assert_eq!(resp.status(), 204);
    // The session is rotated: new cookies work, the previous token does not.
    let rotated = crate::identity::tests::cookies(&resp, me.user_id);
    assert_ne!(rotated.cookie, me.cookie);
    for (session, status) in [
        (&rotated, 200),
        (&me, 401),
        (&other_device, 401),
        (&bystander, 200),
    ] {
        assert_eq!(
            api(&pool, "GET", "/user", Some(session), Value::Null)
                .await
                .status(),
            status
        );
    }
    let after = sqlx::query!(
        r#"SELECT id,expires_at::text AS "expires_at!" FROM sessions WHERE user_id=$1 AND revoked_at IS NULL"#,
        me.user_id
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(after.len(), 1);
    assert_ne!(after[0].id, before.id);
    assert_eq!(after[0].expires_at, before.expires_at);
    // The old password is gone, the new one works.
    assert_eq!(
        sign_in(&pool, &username, password.expose_secret()).await,
        401
    );
    assert_eq!(sign_in(&pool, &username, next.expose_secret()).await, 200);
    let unused = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM password_resets WHERE user_id=$1 AND used_at IS NULL"#,
        me.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(unused, 0);
    let audit =
        sqlx::query!("SELECT actor_id,entity_id FROM audit_events WHERE action='password.change'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!(
        (audit[0].actor_id, audit[0].entity_id),
        (Some(me.user_id), Some(me.user_id))
    );
    let notice = sqlx::query_scalar!(
        "SELECT payload FROM jobs WHERE kind='send_email' AND payload->>'event'='password_changed'"
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        notice,
        vec![json!({"event":"password_changed","user_id":me.user_id})]
    );
    let stored = db::password_hash(&pool, me.user_id).await.unwrap().unwrap();
    assert!(stored.starts_with("$argon2id$v=19$m=65536,t=3,p=1$"));
    assert!(!stored.contains(next.expose_secret()));
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn password_change_refuses_impersonation_and_locked_accounts(pool: PgPool) {
    let _argon = crate::identity::tests::argon_serial().await;
    let admin = signed_in(&pool, true, true).await;
    let target = signed_in(&pool, false, false).await;
    let password = with_password(&pool, target.user_id).await;
    let resp = api(
        &pool,
        "POST",
        &format!("/admin/users/{}/impersonate", target.user_id),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(resp.status(), 204);
    let session = crate::identity::tests::cookies(&resp, target.user_id);
    let next = crypto::token().unwrap();
    let body = change(password.expose_secret(), next.expose_secret());
    assert_eq!(
        api(&pool, "PUT", "/user/password", Some(&session), body.clone())
            .await
            .status(),
        403
    );
    // A soft-locked account cannot be changed even with the right password.
    sqlx::query!(
        "UPDATE users SET locked_until=now()+interval '30 minutes' WHERE id=$1",
        target.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        api(&pool, "PUT", "/user/password", Some(&target), body)
            .await
            .status(),
        403
    );
    assert_eq!(
        db::password_hash(&pool, target.user_id).await.unwrap(),
        None
    );
    sqlx::query!(
        "UPDATE users SET locked_until=NULL WHERE id=$1",
        target.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    let username = db::account(&pool, target.user_id).await.unwrap().username;
    assert_eq!(
        sign_in(&pool, &username, password.expose_secret()).await,
        200
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn password_change_is_rate_limited(pool: PgPool) {
    let _argon = crate::identity::tests::argon_serial().await;
    let me = signed_in(&pool, false, false).await;
    let password = with_password(&pool, me.user_id).await;
    let next = crypto::token().unwrap();
    for _ in 0..10 {
        let resp = api(
            &pool,
            "PUT",
            "/user/password",
            Some(&me),
            change("", next.expose_secret()),
        )
        .await;
        assert_eq!(resp.status(), 403);
    }
    let resp = api(
        &pool,
        "PUT",
        "/user/password",
        Some(&me),
        change(password.expose_secret(), next.expose_secret()),
    )
    .await;
    assert_eq!(resp.status(), 429);
    assert!(resp.headers().contains_key("retry-after"));
    let username = db::account(&pool, me.user_id).await.unwrap().username;
    assert_eq!(
        sign_in(&pool, &username, password.expose_secret()).await,
        200
    );
}

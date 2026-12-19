//! Project and group avatars: who may set, remove and see them.
use super::*;
use axum::http::header;
use base64::{Engine, engine::general_purpose::STANDARD};

fn png(shade: u8) -> String {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, 8, 8);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .add_text_chunk("Comment".into(), "secret-metadata".into())
        .unwrap();
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[shade; 8 * 8 * 3]).unwrap();
    writer.finish().unwrap();
    STANDARD.encode(out)
}

fn gif() -> String {
    let mut out = Vec::new();
    {
        let mut e = gif::Encoder::new(&mut out, 8, 8, &[]).unwrap();
        e.set_repeat(gif::Repeat::Infinite).unwrap();
        for shade in [0u8, 120, 240] {
            let mut rgba: Vec<u8> = (0..64)
                .flat_map(|_| [shade, 90, 255 - shade, 255])
                .collect();
            let mut f = gif::Frame::from_rgba_speed(8, 8, &mut rgba, 30);
            f.delay = 10;
            e.write_frame(&f).unwrap();
        }
    }
    STANDARD.encode(out)
}

/// A request outside `/api/v1` (the image itself), with optional `If-None-Match`.
async fn image(
    pool: &PgPool,
    path: &str,
    session: Option<&TestSession>,
    known: Option<&str>,
) -> Response {
    let mut builder = Request::builder().method("GET").uri(path);
    if let Some(s) = session {
        builder = builder.header("cookie", &s.cookie);
    }
    if let Some(tag) = known {
        builder = builder.header("if-none-match", tag);
    }
    routes::app()
        .layer(Extension(pool.clone()))
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn status(
    pool: &PgPool,
    method: &str,
    path: &str,
    session: Option<&TestSession>,
    body: Value,
) -> StatusCode {
    request(pool, method, path, session, None, body)
        .await
        .status()
}

async fn new_group(pool: &PgPool, owner: &TestSession, path: &str) -> Value {
    ok(request(
        pool,
        "POST",
        "/groups",
        Some(owner),
        None,
        json!({"name":path,"path":path}),
    )
    .await)
    .await
}

async fn new_project(pool: &PgPool, owner: &TestSession, group: &Value, path: &str) -> i64 {
    ok(request(
        pool,
        "POST",
        "/projects",
        Some(owner),
        None,
        json!({"name":path,"path":path,"namespace_id":group["namespace_id"],"visibility":"private"}),
    )
    .await)
    .await["id"]
        .as_i64()
        .unwrap()
}

async fn grant(pool: &PgPool, owner: &TestSession, path: &str, user: &TestSession, level: i16) {
    ok(request(
        pool,
        "POST",
        &format!("{path}/members"),
        Some(owner),
        None,
        json!({"user_id":user.user_id,"access_level":level}),
    )
    .await)
    .await;
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn project_avatar_policy_matrix(pool: PgPool) {
    let owner = signed_in(&pool, false, false).await;
    let maintainer = signed_in(&pool, false, false).await;
    let developer = signed_in(&pool, false, false).await;
    let guest = signed_in(&pool, false, false).await;
    let outsider = signed_in(&pool, false, false).await;
    let team = new_group(&pool, &owner, "avatar-team").await;
    let id = new_project(&pool, &owner, &team, "avatar-code").await;
    let project = format!("/projects/{id}");
    let avatar = format!("{project}/avatar");
    grant(&pool, &owner, &project, &maintainer, 40).await;
    grant(&pool, &owner, &project, &developer, 30).await;
    grant(&pool, &owner, &project, &guest, 10).await;
    let body = json!({"avatar_png": png(40)});

    // Setting: hidden for anonymous and non-members, forbidden below Maintainer.
    assert_eq!(
        status(&pool, "PUT", &avatar, None, body.clone()).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status(&pool, "PUT", &avatar, Some(&outsider), body.clone()).await,
        StatusCode::NOT_FOUND
    );
    for member in [&guest, &developer] {
        assert_eq!(
            status(&pool, "PUT", &avatar, Some(member), body.clone()).await,
            StatusCode::FORBIDDEN
        );
    }
    // Exactly one image, and it must decode.
    for bad in [
        json!({}),
        json!({"avatar_png": png(1), "avatar_gif": gif()}),
        json!({"avatar_png": STANDARD.encode(b"<svg onload=alert(1)>")}),
        json!({"avatar_gif": png(1)}),
    ] {
        assert_eq!(
            status(&pool, "PUT", &avatar, Some(&maintainer), bad).await,
            StatusCode::BAD_REQUEST
        );
    }
    let updated = ok(request(&pool, "PUT", &avatar, Some(&maintainer), None, body).await).await;
    let path = updated["avatar_path"].as_str().unwrap().to_owned();
    assert!(path.starts_with(&format!("/-/avatars/project/{id}?v=")));
    // Single and list responses carry it.
    let single = ok(request(&pool, "GET", &project, Some(&guest), None, Value::Null).await).await;
    assert_eq!(single["avatar_path"], path.as_str());
    let listed =
        ok(request(&pool, "GET", "/projects", Some(&guest), None, Value::Null).await).await;
    assert_eq!(listed[0]["avatar_path"], path.as_str());
    let children = ok(request(
        &pool,
        "GET",
        &format!("/groups/{}/projects", team["id"]),
        Some(&owner),
        None,
        Value::Null,
    )
    .await)
    .await;
    assert_eq!(children[0]["avatar_path"], path.as_str());

    // Seeing: the lowest role may, anonymous and non-members get 404.
    assert_eq!(
        image(&pool, &path, None, None).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        image(&pool, &path, Some(&outsider), None).await.status(),
        StatusCode::NOT_FOUND
    );
    let served = image(&pool, &path, Some(&guest), None).await;
    assert_eq!(served.status(), StatusCode::OK);
    let h = served.headers().clone();
    assert_eq!(h[header::CONTENT_TYPE], "image/png");
    assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(
        h[header::CONTENT_SECURITY_POLICY],
        "default-src 'none'; sandbox"
    );
    assert_eq!(h[header::CACHE_CONTROL], "private, max-age=3600");
    let bytes = to_bytes(served.into_body(), 1 << 20).await.unwrap();
    assert!(bytes.starts_with(b"\x89PNG"));
    // Re-encoded: the uploaded metadata is gone.
    assert!(!bytes.windows(15).any(|w| w == b"secret-metadata"));
    let tag = h[header::ETAG].to_str().unwrap();
    assert_eq!(
        image(&pool, &path, Some(&guest), Some(tag)).await.status(),
        StatusCode::NOT_MODIFIED
    );
    assert_eq!(
        image(&pool, &format!("{path}&still=1"), Some(&guest), None)
            .await
            .status(),
        StatusCode::OK
    );
    // Another project's id never serves this image.
    assert_eq!(
        image(&pool, "/-/avatars/project/999999", Some(&owner), None)
            .await
            .status(),
        StatusCode::NOT_FOUND
    );

    // Removing follows the same roles.
    assert_eq!(
        status(&pool, "DELETE", &avatar, None, Value::Null).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status(&pool, "DELETE", &avatar, Some(&outsider), Value::Null).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status(&pool, "DELETE", &avatar, Some(&developer), Value::Null).await,
        StatusCode::FORBIDDEN
    );
    let removed = ok(request(
        &pool,
        "DELETE",
        &avatar,
        Some(&maintainer),
        None,
        Value::Null,
    )
    .await)
    .await;
    assert!(removed["avatar_path"].is_null());
    assert_eq!(
        image(&pool, &path, Some(&guest), None).await.status(),
        StatusCode::NOT_FOUND
    );
    let actions: Vec<String> = sqlx::query_scalar!(
        "SELECT action FROM audit_events WHERE entity_type='project' AND entity_id=$1
        AND action LIKE 'avatar.%' ORDER BY id",
        id
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(actions, ["avatar.update", "avatar.remove"]);

    // An archived project is read-only.
    ok(request(
        &pool,
        "POST",
        &format!("{project}/archive"),
        Some(&owner),
        None,
        json!({}),
    )
    .await)
    .await;
    assert_eq!(
        status(
            &pool,
            "PUT",
            &avatar,
            Some(&owner),
            json!({"avatar_png": png(9)})
        )
        .await,
        StatusCode::CONFLICT
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn group_avatar_policy_matrix(pool: PgPool) {
    let owner = signed_in(&pool, false, false).await;
    let maintainer = signed_in(&pool, false, false).await;
    let guest = signed_in(&pool, false, false).await;
    let inside = signed_in(&pool, false, false).await;
    let outsider = signed_in(&pool, false, false).await;
    let team = new_group(&pool, &owner, "avatar-group").await;
    let id = team["id"].as_i64().unwrap();
    let group = format!("/groups/{id}");
    let avatar = format!("{group}/avatar");
    grant(&pool, &owner, &group, &maintainer, 40).await;
    grant(&pool, &owner, &group, &guest, 10).await;
    // A direct member of a project inside sees the group in a limited way.
    let project = new_project(&pool, &owner, &team, "inner").await;
    grant(&pool, &owner, &format!("/projects/{project}"), &inside, 30).await;
    let body = json!({"avatar_gif": gif()});

    assert_eq!(
        status(&pool, "PUT", &avatar, None, body.clone()).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status(&pool, "PUT", &avatar, Some(&outsider), body.clone()).await,
        StatusCode::NOT_FOUND
    );
    for member in [&inside, &guest, &maintainer] {
        assert_eq!(
            status(&pool, "PUT", &avatar, Some(member), body.clone()).await,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        status(&pool, "PUT", &avatar, Some(&owner), json!({})).await,
        StatusCode::BAD_REQUEST
    );
    let updated = ok(request(&pool, "PUT", &avatar, Some(&owner), None, body).await).await;
    let path = updated["avatar_path"].as_str().unwrap().to_owned();
    assert!(path.starts_with(&format!("/-/avatars/group/{id}?v=")));
    let listed = ok(request(&pool, "GET", "/groups", Some(&guest), None, Value::Null).await).await;
    assert_eq!(listed[0]["avatar_path"], path.as_str());

    assert_eq!(
        image(&pool, &path, None, None).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        image(&pool, &path, Some(&outsider), None).await.status(),
        StatusCode::NOT_FOUND
    );
    // Members and limited viewers see the animation; the still is a PNG.
    for viewer in [&guest, &inside] {
        let served = image(&pool, &path, Some(viewer), None).await;
        assert_eq!(served.status(), StatusCode::OK);
        assert_eq!(served.headers()[header::CONTENT_TYPE], "image/gif");
    }
    let still = image(&pool, &format!("{path}&still=1"), Some(&inside), None).await;
    assert_eq!(still.headers()[header::CONTENT_TYPE], "image/png");

    for (who, expected) in [
        (None, StatusCode::NOT_FOUND),
        (Some(&outsider), StatusCode::NOT_FOUND),
        (Some(&inside), StatusCode::FORBIDDEN),
        (Some(&maintainer), StatusCode::FORBIDDEN),
    ] {
        assert_eq!(
            status(&pool, "DELETE", &avatar, who, Value::Null).await,
            expected
        );
    }
    let removed =
        ok(request(&pool, "DELETE", &avatar, Some(&owner), None, Value::Null).await).await;
    assert!(removed["avatar_path"].is_null());
    assert_eq!(
        image(&pool, &path, Some(&guest), None).await.status(),
        StatusCode::NOT_FOUND
    );
}

//! Project and group avatars (GitLab: Settings > General). Maintainers set a project's
//! avatar and Owners a group's; whoever may see the project or group may see its avatar,
//! and everyone else gets 404. Uploads are decoded and re-encoded like user avatars
//! (docs/SECURITY.md, "Uploads"): nothing a user sent is stored or served.
use super::*;
use crate::identity::{AvatarQuery, image_response, known_version, reencode};
use bigit_server::contract::SetAvatar;
use db::avatars::{self as store, Image, Outcome};

pub(super) fn register(mut app: Router) -> Router {
    // A base64 GIF of 2 MiB is about 2.8 MB of JSON: above axum's 2 MB default.
    let uploads = api::set_group_avatar(
        api::set_project_avatar(Router::new(), set_project),
        set_group,
    )
    .layer(axum::extract::DefaultBodyLimit::max(3 * 1024 * 1024));
    app = app.merge(uploads);
    app = api::remove_project_avatar(app, remove_project);
    app = api::remove_group_avatar(app, remove_group);
    app = api::project_avatar(app, project_avatar);
    api::group_avatar(app, group_avatar)
}

fn applied(outcome: std::result::Result<Outcome, bigit_db::Error>) -> Result<()> {
    match outcome.map_err(|_| DB)? {
        Outcome::Applied => Ok(()),
        Outcome::Hidden => Err(HIDDEN),
        Outcome::Forbidden => Err(Status::FORBIDDEN),
        Outcome::Conflict => Err(Status::CONFLICT),
    }
}

/// Maintainer or Owner of a project that is not archived; hidden projects are 404.
async fn manageable_project(a: &Authorized, id: i64) -> Result<()> {
    let project = a.project(Lookup::Id(id), Action::Read).await?;
    if project.level < 40 {
        return Err(Status::FORBIDDEN);
    }
    if project.archived {
        return Err(Status::CONFLICT);
    }
    Ok(())
}

/// Owner of the group; hidden groups are 404 (limited viewers see it, so they get 403).
async fn manageable_group(a: &Authorized, id: i64) -> Result<()> {
    let group = a.visible_group(Lookup::Id(id)).await?;
    if group.level < 50 {
        return Err(Status::FORBIDDEN);
    }
    Ok(())
}

/// The re-encoded upload: exactly one of `avatar_png` and `avatar_gif`.
async fn upload(a: &Authorized, input: SetAvatar) -> Result<bigit_core::avatar::Avatar> {
    if input.avatar_png.is_some() == input.avatar_gif.is_some() {
        return Err(BAD);
    }
    a.limit(Bucket::Avatar).await?;
    reencode(input.avatar_png, input.avatar_gif).await
}

async fn project_json_of(a: &Authorized, id: i64) -> Result<Json<Project>> {
    Ok(Json(project_json(
        a.project(Lookup::Id(id), Action::Read).await?,
    )))
}

async fn group_json_of(a: &Authorized, id: i64) -> Result<Json<Group>> {
    Ok(Json(group_json(a.visible_group(Lookup::Id(id)).await?)))
}

async fn set_project(
    a: Authorized,
    Path(id): Path<i64>,
    Json(input): Json<SetAvatar>,
) -> Result<Json<Project>> {
    manageable_project(&a, id).await?;
    let image = upload(&a, input).await?;
    let image = Image {
        png: &image.png,
        gif: image.gif.as_deref(),
    };
    applied(store::set_project(&a.pool, a.viewer, id, Some(image)).await)?;
    project_json_of(&a, id).await
}

async fn remove_project(a: Authorized, Path(id): Path<i64>) -> Result<Json<Project>> {
    manageable_project(&a, id).await?;
    applied(store::set_project(&a.pool, a.viewer, id, None).await)?;
    project_json_of(&a, id).await
}

async fn set_group(
    a: Authorized,
    Path(id): Path<i64>,
    Json(input): Json<SetAvatar>,
) -> Result<Json<Group>> {
    manageable_group(&a, id).await?;
    let image = upload(&a, input).await?;
    let image = Image {
        png: &image.png,
        gif: image.gif.as_deref(),
    };
    applied(store::set_group(&a.pool, a.viewer, id, Some(image)).await)?;
    group_json_of(&a, id).await
}

async fn remove_group(a: Authorized, Path(id): Path<i64>) -> Result<Json<Group>> {
    manageable_group(&a, id).await?;
    applied(store::set_group(&a.pool, a.viewer, id, None).await)?;
    group_json_of(&a, id).await
}

async fn project_avatar(
    a: Authorized,
    Path(id): Path<i64>,
    Query(q): Query<AvatarQuery>,
    headers: HeaderMap,
) -> Result<Response> {
    a.project(Lookup::Id(id), Action::Read).await?;
    let image = store::project(&a.pool, id, known_version(&headers, q.still), q.still)
        .await
        .map_err(|_| DB)?
        .ok_or(HIDDEN)?;
    image_response(image, q.still)
}

async fn group_avatar(
    a: Authorized,
    Path(id): Path<i64>,
    Query(q): Query<AvatarQuery>,
    headers: HeaderMap,
) -> Result<Response> {
    a.visible_group(Lookup::Id(id)).await?;
    let image = store::group(&a.pool, id, known_version(&headers, q.still), q.still)
        .await
        .map_err(|_| DB)?
        .ok_or(HIDDEN)?;
    image_response(image, q.still)
}

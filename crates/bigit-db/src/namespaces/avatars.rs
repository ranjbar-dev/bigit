//! Project and group avatars (GitLab: Settings > General > avatar): the server's own
//! re-encoded PNG still and, for an animated one, its GIF, stored like `user_avatars`.
//! A change rechecks the role under the row lock and is audited in the same transaction.
use crate::profile::AvatarImage;
use serde_json::json;
use sqlx::{PgPool, Result};

/// A re-encoded image: the PNG still and, for an animated avatar, the GIF.
pub struct Image<'a> {
    pub png: &'a [u8],
    pub gif: Option<&'a [u8]>,
}

pub enum Outcome {
    Applied,
    /// Missing or deleted.
    Hidden,
    /// The viewer is below Maintainer (project) or Owner (group).
    Forbidden,
    /// The project is archived.
    Conflict,
}

/// Set (`Some`) or remove (`None`) a project's avatar, as a Maintainer or Owner.
pub async fn set_project(
    pool: &PgPool,
    viewer: i64,
    id: i64,
    image: Option<Image<'_>>,
) -> Result<Outcome> {
    let mut tx = pool.begin().await?;
    let Some(row) = sqlx::query!(
        r#"SELECT (archived_at IS NOT NULL) AS "archived!",
        effective_level($2,namespace_id,id) AS "level!"
        FROM projects WHERE id=$1 AND deleted_at IS NULL FOR UPDATE"#,
        id,
        viewer
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(Outcome::Hidden);
    };
    if row.level < 40 {
        return Ok(Outcome::Forbidden);
    }
    if row.archived {
        return Ok(Outcome::Conflict);
    }
    let (png, gif) = match &image {
        Some(i) => (Some(i.png), i.gif),
        None => (None, None),
    };
    // The version suffix busts caches whenever the image changes.
    sqlx::query!(
        "UPDATE projects SET avatar_path=CASE WHEN $2::bytea IS NULL THEN NULL
            ELSE '/-/avatars/project/'||id||'?v='||left(encode(sha256(coalesce($3::bytea,$2::bytea)),'hex'),16) END
        WHERE id=$1",
        id,
        png,
        gif
    )
    .execute(&mut *tx)
    .await?;
    if let Some(png) = png {
        sqlx::query!(
            "INSERT INTO project_avatars(project_id,png,gif) VALUES($1,$2,$3)
            ON CONFLICT(project_id) DO UPDATE SET png=excluded.png,gif=excluded.gif",
            id,
            png,
            gif
        )
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query!("DELETE FROM project_avatars WHERE project_id=$1", id)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
        VALUES($1,$2,'project',$3,$4)",
        viewer,
        if png.is_some() {
            "avatar.update"
        } else {
            "avatar.remove"
        },
        id,
        json!({ "animated": gif.is_some() })
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Outcome::Applied)
}

/// Set (`Some`) or remove (`None`) a group's avatar, as an Owner.
pub async fn set_group(
    pool: &PgPool,
    viewer: i64,
    id: i64,
    image: Option<Image<'_>>,
) -> Result<Outcome> {
    let mut tx = pool.begin().await?;
    let Some(level) = sqlx::query_scalar!(
        r#"SELECT effective_level($2,namespace_id,NULL) AS "level!"
        FROM groups WHERE id=$1 AND deleted_at IS NULL FOR UPDATE"#,
        id,
        viewer
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(Outcome::Hidden);
    };
    if level < 50 {
        return Ok(Outcome::Forbidden);
    }
    let (png, gif) = match &image {
        Some(i) => (Some(i.png), i.gif),
        None => (None, None),
    };
    sqlx::query!(
        "UPDATE groups SET avatar_path=CASE WHEN $2::bytea IS NULL THEN NULL
            ELSE '/-/avatars/group/'||id||'?v='||left(encode(sha256(coalesce($3::bytea,$2::bytea)),'hex'),16) END
        WHERE id=$1",
        id,
        png,
        gif
    )
    .execute(&mut *tx)
    .await?;
    if let Some(png) = png {
        sqlx::query!(
            "INSERT INTO group_avatars(group_id,png,gif) VALUES($1,$2,$3)
            ON CONFLICT(group_id) DO UPDATE SET png=excluded.png,gif=excluded.gif",
            id,
            png,
            gif
        )
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query!("DELETE FROM group_avatars WHERE group_id=$1", id)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
        VALUES($1,$2,'group',$3,$4)",
        viewer,
        if png.is_some() {
            "avatar.update"
        } else {
            "avatar.remove"
        },
        id,
        json!({ "animated": gif.is_some() })
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Outcome::Applied)
}

/// A project's avatar: the animation when there is one, or the PNG still (`still`).
/// The caller has already checked that the viewer may read the project.
pub async fn project(
    pool: &PgPool,
    id: i64,
    known: Option<&str>,
    still: bool,
) -> Result<Option<AvatarImage>> {
    sqlx::query_as!(
        AvatarImage,
        r#"SELECT split_part(p.avatar_path,'?v=',2) AS "version!",
        CASE WHEN split_part(p.avatar_path,'?v=',2) IS DISTINCT FROM $2
            THEN CASE WHEN $3 THEN a.png ELSE coalesce(a.gif,a.png) END END AS bytes,
        (a.gif IS NOT NULL AND NOT $3) AS "gif!"
        FROM projects p JOIN project_avatars a ON a.project_id=p.id
        WHERE p.id=$1 AND p.deleted_at IS NULL AND p.avatar_path IS NOT NULL"#,
        id,
        known,
        still
    )
    .fetch_optional(pool)
    .await
}

/// A group's avatar, like [`project`].
pub async fn group(
    pool: &PgPool,
    id: i64,
    known: Option<&str>,
    still: bool,
) -> Result<Option<AvatarImage>> {
    sqlx::query_as!(
        AvatarImage,
        r#"SELECT split_part(g.avatar_path,'?v=',2) AS "version!",
        CASE WHEN split_part(g.avatar_path,'?v=',2) IS DISTINCT FROM $2
            THEN CASE WHEN $3 THEN a.png ELSE coalesce(a.gif,a.png) END END AS bytes,
        (a.gif IS NOT NULL AND NOT $3) AS "gif!"
        FROM groups g JOIN group_avatars a ON a.group_id=g.id
        WHERE g.id=$1 AND g.deleted_at IS NULL AND g.avatar_path IS NOT NULL"#,
        id,
        known,
        still
    )
    .fetch_optional(pool)
    .await
}

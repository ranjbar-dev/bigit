//! Releases (one per tag), their asset links and milestones.
use sqlx::{PgConnection, PgPool, Result};

pub struct Release {
    pub id: i64,
    pub tag: String,
    pub name: String,
    pub description_md: String,
    pub author_id: Option<i64>,
    pub commit_sha: String,
    pub released_at: String,
    pub created_at: String,
    pub upcoming: bool,
    /// Keyset key: `released_at` in microseconds since the epoch.
    pub key: i64,
}

macro_rules! release_query {
    ($tail:literal $(, $arg:expr)*) => {
        sqlx::query_as!(
            Release,
            r#"SELECT id,tag,name,description_md,author_id,commit_sha,
            to_char(released_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS "released_at!",
            to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS "created_at!",
            released_at>now() AS "upcoming!",
            (extract(epoch FROM released_at)*1000000)::bigint AS "key!"
            FROM releases "# + $tail
            $(, $arg)*
        )
    };
}

/// Newest `released_at` first, after the `(key, id)` cursor.
pub async fn list(
    pool: &PgPool,
    project: i64,
    after: Option<(i64, i64)>,
    limit: i64,
) -> Result<Vec<Release>> {
    let (has, key, id) = match after {
        Some((k, i)) => (true, k, i),
        None => (false, 0, 0),
    };
    release_query!(
        "WHERE project_id=$1 AND (NOT $2 OR ((extract(epoch FROM released_at)*1000000)::bigint,id)<($3,$4))
        ORDER BY released_at DESC,id DESC LIMIT $5",
        project,
        has,
        key,
        id,
        limit
    )
    .fetch_all(pool)
    .await
}

pub async fn get(pool: &PgPool, project: i64, tag: &str) -> Result<Option<Release>> {
    release_query!("WHERE project_id=$1 AND tag=$2", project, tag)
        .fetch_optional(pool)
        .await
}

/// The newest release that is not upcoming.
pub async fn latest(pool: &PgPool, project: i64) -> Result<Option<Release>> {
    release_query!(
        "WHERE project_id=$1 AND released_at<=now() ORDER BY released_at DESC,id DESC LIMIT 1",
        project
    )
    .fetch_optional(pool)
    .await
}

pub struct NewRelease<'a> {
    pub project_id: i64,
    pub tag: &'a str,
    pub name: &'a str,
    pub description: &'a str,
    pub author_id: i64,
    pub commit_sha: &'a str,
    /// RFC 3339; `None` is now.
    pub released_at: Option<&'a str>,
}

/// `None` when the tag already has a release.
pub async fn create(tx: &mut PgConnection, r: &NewRelease<'_>) -> Result<Option<i64>> {
    sqlx::query_scalar!(
        "INSERT INTO releases(project_id,tag,name,description_md,author_id,commit_sha,released_at)
        VALUES($1,$2,$3,$4,$5,$6,coalesce($7::text::timestamptz,now()))
        ON CONFLICT (project_id,tag) DO NOTHING RETURNING id",
        r.project_id,
        r.tag,
        r.name,
        r.description,
        r.author_id,
        r.commit_sha,
        r.released_at
    )
    .fetch_optional(&mut *tx)
    .await
}

pub async fn update(
    tx: &mut PgConnection,
    id: i64,
    name: Option<&str>,
    description: Option<&str>,
    released_at: Option<&str>,
) -> Result<()> {
    sqlx::query!(
        "UPDATE releases SET name=coalesce($2,name),description_md=coalesce($3,description_md),
        released_at=coalesce($4::text::timestamptz,released_at),updated_at=now() WHERE id=$1",
        id,
        name,
        description,
        released_at
    )
    .execute(&mut *tx)
    .await?;
    Ok(())
}

pub async fn delete(pool: &PgPool, id: i64) -> Result<()> {
    sqlx::query!("DELETE FROM releases WHERE id=$1", id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Milestones of the project or its ancestor groups with these titles.
pub async fn milestones_by_title(
    pool: &PgPool,
    project: i64,
    titles: &[String],
) -> Result<Vec<i64>> {
    sqlx::query_scalar!(
        "SELECT m.id FROM milestones m WHERE m.title=ANY($2) AND (m.project_id=$1
            OR m.group_id=ANY((SELECT ancestor_group_ids(p.namespace_id) FROM projects p WHERE p.id=$1)::bigint[]))",
        project,
        titles
    )
    .fetch_all(pool)
    .await
}

pub async fn set_milestones(tx: &mut PgConnection, release: i64, ids: &[i64]) -> Result<()> {
    sqlx::query!(
        "DELETE FROM release_milestones WHERE release_id=$1 AND milestone_id<>ALL($2)",
        release,
        ids
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO release_milestones(release_id,milestone_id) SELECT $1,unnest($2::bigint[])
        ON CONFLICT DO NOTHING",
        release,
        ids
    )
    .execute(&mut *tx)
    .await?;
    Ok(())
}

pub struct ReleaseMilestone {
    pub release_id: i64,
    pub milestone_id: i64,
}

pub async fn milestones(pool: &PgPool, releases: &[i64]) -> Result<Vec<ReleaseMilestone>> {
    sqlx::query_as!(
        ReleaseMilestone,
        "SELECT release_id,milestone_id FROM release_milestones WHERE release_id=ANY($1)
        ORDER BY release_id,milestone_id",
        releases
    )
    .fetch_all(pool)
    .await
}

pub struct Link {
    pub id: i64,
    pub release_id: i64,
    pub name: String,
    pub url: String,
    pub link_type: String,
}

pub async fn links(pool: &PgPool, releases: &[i64]) -> Result<Vec<Link>> {
    sqlx::query_as!(
        Link,
        "SELECT id,release_id,name,url,link_type FROM release_links WHERE release_id=ANY($1)
        ORDER BY release_id,id",
        releases
    )
    .fetch_all(pool)
    .await
}

pub async fn link(pool: &PgPool, release: i64, id: i64) -> Result<Option<Link>> {
    sqlx::query_as!(
        Link,
        "SELECT id,release_id,name,url,link_type FROM release_links WHERE release_id=$1 AND id=$2",
        release,
        id
    )
    .fetch_optional(pool)
    .await
}

/// `None` when the release already has a link with this name or URL.
pub async fn add_link(
    tx: &mut PgConnection,
    release: i64,
    name: &str,
    url: &str,
    link_type: &str,
) -> Result<Option<Link>> {
    sqlx::query_as!(
        Link,
        "INSERT INTO release_links(release_id,name,url,link_type) VALUES($1,$2,$3,$4)
        ON CONFLICT DO NOTHING RETURNING id,release_id,name,url,link_type",
        release,
        name,
        url,
        link_type
    )
    .fetch_optional(&mut *tx)
    .await
}

/// `Err` with a unique violation when the new name or URL is taken.
pub async fn update_link(
    pool: &PgPool,
    release: i64,
    id: i64,
    name: Option<&str>,
    url: Option<&str>,
    link_type: Option<&str>,
) -> Result<Option<Link>> {
    sqlx::query_as!(
        Link,
        "UPDATE release_links SET name=coalesce($3,name),url=coalesce($4,url),
        link_type=coalesce($5,link_type),updated_at=now() WHERE release_id=$1 AND id=$2
        RETURNING id,release_id,name,url,link_type",
        release,
        id,
        name,
        url,
        link_type
    )
    .fetch_optional(pool)
    .await
}

pub async fn delete_link(pool: &PgPool, release: i64, id: i64) -> Result<bool> {
    Ok(sqlx::query!(
        "DELETE FROM release_links WHERE release_id=$1 AND id=$2",
        release,
        id
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

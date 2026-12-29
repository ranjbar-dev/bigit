//! Snippets: metadata rows. Files live in the snippet's repository; `file_paths` and
//! `head_sha` mirror its head for list pages. Visibility is `snippet_visible`.
use sqlx::{PgConnection, PgPool, Result};

pub struct Snippet {
    pub id: i64,
    pub project_id: Option<i64>,
    pub author_id: i64,
    pub title: String,
    pub description: String,
    pub visibility: String,
    pub file_paths: Vec<String>,
    pub head_sha: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

macro_rules! snippet_query {
    ($tail:literal $(, $arg:expr)*) => {
        sqlx::query_as!(
            Snippet,
            r#"SELECT s.id,s.project_id,s.author_id,s.title,s.description,s.visibility,s.file_paths,s.head_sha,
            to_char(s.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS "created_at!",
            to_char(s.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS "updated_at!"
            FROM snippets s "# + $tail
            $(, $arg)*
        )
    };
}

/// A snippet `viewer` can read.
pub async fn visible(pool: &PgPool, viewer: i64, id: i64) -> Result<Option<Snippet>> {
    snippet_query!("WHERE s.id=$2 AND snippet_visible($1,s.id)", viewer, id)
        .fetch_optional(pool)
        .await
}

/// The viewer's personal snippets, newest first, before `before` (0: from the newest).
pub async fn mine(pool: &PgPool, viewer: i64, before: i64, limit: i64) -> Result<Vec<Snippet>> {
    snippet_query!(
        "WHERE s.project_id IS NULL AND s.author_id=$1 AND ($2::bigint=0 OR s.id<$2)
        ORDER BY s.id DESC LIMIT $3",
        viewer,
        before,
        limit
    )
    .fetch_all(pool)
    .await
}

/// Personal snippets the viewer can read (their own and internal ones), of one author when
/// given.
pub async fn personal(
    pool: &PgPool,
    viewer: i64,
    author: Option<i64>,
    before: i64,
    limit: i64,
) -> Result<Vec<Snippet>> {
    snippet_query!(
        "WHERE s.project_id IS NULL AND (s.author_id=$1 OR s.visibility='internal') AND ($2::bigint=0 OR s.id<$2)
        AND EXISTS(SELECT 1 FROM users u WHERE u.id=$1 AND u.state='active')
        AND ($4::bigint IS NULL OR s.author_id=$4)
        ORDER BY s.id DESC LIMIT $3",
        viewer,
        before,
        limit,
        author
    )
    .fetch_all(pool)
    .await
}

/// Snippets of a project the viewer can read (internal snippets of internal projects for
/// non-members), newest first.
pub async fn of_project(
    pool: &PgPool,
    project: i64,
    viewer_level: i16,
    project_internal: bool,
    before: i64,
    limit: i64,
) -> Result<Vec<Snippet>> {
    snippet_query!(
        "WHERE s.project_id=$1 AND ($2::smallint>=10 OR ($3 AND s.visibility='internal'))
        AND ($4::bigint=0 OR s.id<$4) ORDER BY s.id DESC LIMIT $5",
        project,
        viewer_level,
        project_internal,
        before,
        limit
    )
    .fetch_all(pool)
    .await
}

pub async fn create(
    tx: &mut PgConnection,
    project: Option<i64>,
    author: i64,
    title: &str,
    description: &str,
    visibility: &str,
) -> Result<i64> {
    sqlx::query_scalar!(
        "INSERT INTO snippets(project_id,author_id,title,description,visibility) VALUES($1,$2,$3,$4,$5)
        RETURNING id",
        project,
        author,
        title,
        description,
        visibility
    )
    .fetch_one(&mut *tx)
    .await
}

/// Record the repository head and its files after a commit or a push.
pub async fn set_files(db: &mut PgConnection, id: i64, head: &str, paths: &[String]) -> Result<()> {
    sqlx::query!(
        "UPDATE snippets SET head_sha=$2,file_paths=$3,updated_at=now() WHERE id=$1",
        id,
        head,
        paths
    )
    .execute(&mut *db)
    .await?;
    Ok(())
}

pub async fn update(
    db: &mut PgConnection,
    id: i64,
    title: Option<&str>,
    description: Option<&str>,
    visibility: Option<&str>,
) -> Result<()> {
    sqlx::query!(
        "UPDATE snippets SET title=coalesce($2,title),description=coalesce($3,description),
        visibility=coalesce($4,visibility),updated_at=now() WHERE id=$1",
        id,
        title,
        description,
        visibility
    )
    .execute(&mut *db)
    .await?;
    Ok(())
}

pub async fn delete(pool: &PgPool, id: i64) -> Result<()> {
    sqlx::query!("DELETE FROM snippets WHERE id=$1", id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Whether the project's snippets are enabled.
pub async fn enabled(pool: &PgPool, project: i64) -> Result<bool> {
    Ok(sqlx::query_scalar!(
        "SELECT snippets_enabled FROM projects WHERE id=$1 AND deleted_at IS NULL",
        project
    )
    .fetch_optional(pool)
    .await?
    .unwrap_or(false))
}

/// The project path of a project snippet (for clone URLs), if any.
pub async fn project_path(pool: &PgPool, project: i64) -> Result<Option<String>> {
    sqlx::query_scalar!(
        r#"SELECT full_path::text AS "p!" FROM projects WHERE id=$1"#,
        project
    )
    .fetch_optional(pool)
    .await
}

/// A snippet `user` can read over Git, with what decides whether they may push: the
/// author, the project, the caller's level in it and whether it is archived.
pub struct GitAccess {
    pub author_id: i64,
    pub project_id: Option<i64>,
    pub level: i16,
    pub archived: bool,
}

pub async fn git_access(pool: &PgPool, user: i64, id: i64) -> Result<Option<GitAccess>> {
    sqlx::query_as!(
        GitAccess,
        r#"SELECT s.author_id,s.project_id,
        coalesce((SELECT effective_level($1,p.namespace_id,p.id) FROM projects p WHERE p.id=s.project_id),0)::smallint AS "level!",
        coalesce((SELECT p.archived_at IS NOT NULL FROM projects p WHERE p.id=s.project_id),false) AS "archived!"
        FROM snippets s JOIN users u ON u.id=$1
        WHERE s.id=$2 AND snippet_visible($1,s.id) AND (u.is_bot OR NOT enrollment_due(u.id))"#,
        user,
        id
    )
    .fetch_optional(pool)
    .await
}

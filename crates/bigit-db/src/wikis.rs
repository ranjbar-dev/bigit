//! Wiki settings. Pages live in the wiki repository, not in tables.
use sqlx::{PgPool, Result};

/// Whether the project's wiki is enabled (Settings > General > Visibility).
pub async fn enabled(pool: &PgPool, project: i64) -> Result<bool> {
    Ok(sqlx::query_scalar!(
        "SELECT wiki_enabled FROM projects WHERE id=$1 AND deleted_at IS NULL",
        project
    )
    .fetch_optional(pool)
    .await?
    .unwrap_or(false))
}

/// What a Git client may do with a project's wiki.
pub struct GitAccess {
    pub level: i16,
    pub internal: bool,
    pub archived: bool,
}

/// The caller's access to an enabled wiki: `None` when the project is missing or
/// deleted, the wiki is disabled, or the account may not use Git (inactive, or 2FA
/// enrollment overdue), exactly like project repository access.
pub async fn git_access(pool: &PgPool, user: i64, project: i64) -> Result<Option<GitAccess>> {
    sqlx::query_as!(
        GitAccess,
        r#"SELECT effective_level($1,p.namespace_id,p.id) AS "level!",p.visibility='internal' AS "internal!",
        p.archived_at IS NOT NULL AS "archived!"
        FROM projects p JOIN users u ON u.id=$1
        WHERE p.id=$2 AND p.deleted_at IS NULL AND p.wiki_enabled AND u.state='active'
        AND (u.is_bot OR NOT enrollment_due(u.id))"#,
        user,
        project
    )
    .fetch_optional(pool)
    .await
}

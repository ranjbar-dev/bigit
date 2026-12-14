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

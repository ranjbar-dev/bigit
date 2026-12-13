//! Markdown attachments (`uploads`). Objects live in storage at
//! `uploads/<project_id>/<secret>`; the row holds what serving needs.
use sqlx::{PgPool, Result};

pub struct Upload {
    pub id: i64,
    pub project_id: i64,
    pub secret: String,
    pub file_name: String,
    pub size: i64,
    pub kind: String,
}

pub struct NewUpload<'a> {
    pub project_id: i64,
    pub uploader_id: i64,
    pub secret: &'a str,
    pub file_name: &'a str,
    pub size: i64,
    pub sha256: &'a str,
    pub kind: &'a str,
}

pub async fn insert(pool: &PgPool, u: &NewUpload<'_>) -> Result<i64> {
    sqlx::query_scalar!(
        "INSERT INTO uploads(project_id,uploader_id,secret,file_name,size,sha256,kind)
        VALUES($1,$2,$3,$4,$5,$6,$7) RETURNING id",
        u.project_id,
        u.uploader_id,
        u.secret,
        u.file_name,
        u.size,
        u.sha256,
        u.kind
    )
    .fetch_one(pool)
    .await
}

/// The upload with this secret in this project.
pub async fn find(pool: &PgPool, project_id: i64, secret: &str) -> Result<Option<Upload>> {
    sqlx::query_as!(
        Upload,
        "SELECT id,project_id,secret,file_name,size,kind FROM uploads WHERE secret=$1 AND project_id=$2",
        secret,
        project_id
    )
    .fetch_optional(pool)
    .await
}

//! Batched, viewer-aware resolution of Markdown references (`#1`, `g/p!2`, `@user`).
//! Every lookup takes all candidates of a render batch at once and returns only what the
//! viewer may read, so hidden issues, merge requests and projects stay plain text.
use sqlx::{PgPool, Result};

pub struct Linked {
    /// The path as written (`''` for the current project).
    pub path: String,
    pub iid: i64,
    pub full_path: String,
    pub title: String,
}

/// Issues the viewer can read among `(path, iid)` pairs; `''` means `project_id`.
pub async fn issues(
    pool: &PgPool,
    viewer: i64,
    project_id: Option<i64>,
    paths: &[String],
    iids: &[i64],
) -> Result<Vec<Linked>> {
    sqlx::query_as!(
        Linked,
        r#"SELECT r.path AS "path!",r.iid AS "iid!",p.full_path::text AS "full_path!",i.title
        FROM unnest($3::text[],$4::bigint[]) AS r(path,iid)
        JOIN projects p ON p.id=CASE WHEN r.path='' THEN $2
            ELSE (SELECT q.id FROM projects q WHERE q.full_path=r.path::citext) END
        JOIN issues i ON i.project_id=p.id AND i.iid=r.iid
        WHERE p.deleted_at IS NULL AND issue_visible($1,i.id)"#,
        viewer,
        project_id,
        paths,
        iids
    )
    .fetch_all(pool)
    .await
}

/// Merge requests the viewer can read among `(path, iid)` pairs.
pub async fn merge_requests(
    pool: &PgPool,
    viewer: i64,
    project_id: Option<i64>,
    paths: &[String],
    iids: &[i64],
) -> Result<Vec<Linked>> {
    sqlx::query_as!(
        Linked,
        r#"SELECT r.path AS "path!",r.iid AS "iid!",p.full_path::text AS "full_path!",m.title
        FROM unnest($3::text[],$4::bigint[]) AS r(path,iid)
        JOIN projects p ON p.id=CASE WHEN r.path='' THEN $2
            ELSE (SELECT q.id FROM projects q WHERE q.full_path=r.path::citext) END
        JOIN merge_requests m ON m.project_id=p.id AND m.iid=r.iid
        WHERE p.deleted_at IS NULL AND mr_visible($1,m.id)"#,
        viewer,
        project_id,
        paths,
        iids
    )
    .fetch_all(pool)
    .await
}

pub struct User {
    /// Lowercase username as referenced.
    pub username: String,
    pub name: String,
}

/// Active users among lowercase usernames.
pub async fn users(pool: &PgPool, usernames: &[String]) -> Result<Vec<User>> {
    sqlx::query_as!(
        User,
        r#"SELECT lower(username::text) AS "username!",name FROM users
        WHERE username=ANY($1::text[]::citext[]) AND state='active'"#,
        usernames
    )
    .fetch_all(pool)
    .await
}

pub struct RepoProject {
    /// The path as written (`''` for the current project).
    pub path: String,
    pub id: i64,
    pub full_path: String,
}

/// Projects whose repository the viewer can read (Reporter+, or internal), by path.
pub async fn repositories(
    pool: &PgPool,
    viewer: i64,
    project_id: Option<i64>,
    paths: &[String],
) -> Result<Vec<RepoProject>> {
    sqlx::query_as!(
        RepoProject,
        r#"SELECT r.path AS "path!",p.id,p.full_path::text AS "full_path!"
        FROM unnest($3::text[]) AS r(path)
        JOIN projects p ON p.id=CASE WHEN r.path='' THEN $2
            ELSE (SELECT q.id FROM projects q WHERE q.full_path=r.path::citext) END
        WHERE p.deleted_at IS NULL
        AND (effective_level($1,p.namespace_id,p.id)>=20 OR p.visibility='internal')"#,
        viewer,
        project_id,
        paths
    )
    .fetch_all(pool)
    .await
}

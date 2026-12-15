//! Search (SRCH-1, SRCH-2): the indexing queue, the rows the indexer turns into
//! documents, the viewer's grants used to filter the index, and the authoritative access
//! check of every result page.
//!
//! Documents carry the access facts of their project (id, internal flag, ancestor
//! namespaces) and, for issues, confidentiality, author and assignees. A query filters on
//! the viewer's direct memberships (bounded by the number of memberships, never by the
//! number of projects); the page that comes back is checked again here with the same
//! functions the API uses, so a stale index can never leak a hidden result.
use sqlx::{PgConnection, PgPool, Result};

pub struct QueueItem {
    pub id: i64,
    pub kind: String,
    pub target_id: i64,
    pub seq: i64,
}

/// The oldest waiting documents.
pub async fn next_batch(pool: &PgPool, limit: i64) -> Result<Vec<QueueItem>> {
    sqlx::query_as!(
        QueueItem,
        "SELECT id,kind,target_id,seq FROM search_queue ORDER BY id LIMIT $1",
        limit
    )
    .fetch_all(pool)
    .await
}

/// Removes processed rows unless they changed meanwhile (then they stay queued).
pub async fn done(pool: &PgPool, ids: &[i64], seqs: &[i64]) -> Result<()> {
    sqlx::query!(
        "DELETE FROM search_queue q USING unnest($1::bigint[],$2::bigint[]) AS t(id,seq)
        WHERE q.id=t.id AND q.seq=t.seq",
        ids,
        seqs
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn enqueue(conn: &mut PgConnection, kind: &str, target: i64) -> Result<()> {
    sqlx::query!("SELECT search_enqueue($1,$2)", kind, target)
        .execute(conn)
        .await?;
    Ok(())
}

/// `bigit-admin search-reindex`: rebuild everything, or one project (its document,
/// issues, merge requests and code). Returns `false` for an unknown project.
pub async fn request_reindex(pool: &PgPool, project: Option<i64>) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let queued = match project {
        None => {
            enqueue(&mut tx, "all", 0).await?;
            true
        }
        Some(id) => {
            let exists = sqlx::query_scalar!(
                r#"SELECT EXISTS (SELECT 1 FROM projects WHERE id=$1) AS "e!""#,
                id
            )
            .fetch_one(&mut *tx)
            .await?;
            if exists {
                enqueue(&mut tx, "project_acl", id).await?;
            }
            exists
        }
    };
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
        VALUES(NULL,'admin.search_reindex',$1,$2,'{}'::jsonb)",
        if project.is_some() {
            "project"
        } else {
            "instance"
        },
        project
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(queued)
}

/// Waiting rows (for tests and the admin command).
pub async fn queued(pool: &PgPool) -> Result<i64> {
    sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM search_queue"#)
        .fetch_one(pool)
        .await
}

/// Queue every document of the instance (rebuild) and forget what the code index held.
pub async fn enqueue_everything(pool: &PgPool) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query!("DELETE FROM search_code_state")
        .execute(&mut *tx)
        .await?;
    sqlx::query!(
        "INSERT INTO search_queue(kind,target_id)
        SELECT 'project',id FROM projects WHERE deleted_at IS NULL
        UNION ALL SELECT 'code_full',id FROM projects WHERE deleted_at IS NULL
        UNION ALL SELECT 'issue',id FROM issues
        UNION ALL SELECT 'mr',id FROM merge_requests
        UNION ALL SELECT 'user',id FROM users WHERE state='active'
        ON CONFLICT (kind,target_id) DO UPDATE SET seq=search_queue.seq+1"
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// A project's access changed: rewrite its issues, merge requests and code.
pub async fn enqueue_project_children(pool: &PgPool, project: i64) -> Result<()> {
    sqlx::query!(
        "INSERT INTO search_queue(kind,target_id)
        SELECT 'issue',id FROM issues WHERE project_id=$1
        UNION ALL SELECT 'mr',id FROM merge_requests WHERE project_id=$1
        UNION ALL SELECT 'code_full',$1
        ON CONFLICT (kind,target_id) DO UPDATE SET seq=search_queue.seq+1",
        project
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Every project below namespace `ns` (at any depth), queued as `project` (paths changed)
/// or `project_acl` (ancestors changed).
pub async fn enqueue_namespace_projects(pool: &PgPool, ns: i64, acl: bool) -> Result<()> {
    let kind = if acl { "project_acl" } else { "project" };
    sqlx::query!(
        "WITH RECURSIVE below(id) AS (
            SELECT $1::bigint UNION ALL SELECT n.id FROM namespaces n JOIN below b ON n.parent_id=b.id)
        INSERT INTO search_queue(kind,target_id)
        SELECT $2,p.id FROM projects p JOIN below b ON p.namespace_id=b.id
        ON CONFLICT (kind,target_id) DO UPDATE SET seq=search_queue.seq+1",
        ns,
        kind
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub struct ProjectDoc {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub full_path: String,
    pub description: String,
    pub internal: bool,
    pub namespaces: Vec<i64>,
    pub default_branch: String,
}

/// A live project (`None` once deleted).
pub async fn project_doc(pool: &PgPool, id: i64) -> Result<Option<ProjectDoc>> {
    sqlx::query_as!(
        ProjectDoc,
        r#"SELECT id,name,path::text AS "path!",full_path::text AS "full_path!",description,
        visibility='internal' AS "internal!",namespace_ancestors(namespace_id) AS "namespaces!",default_branch
        FROM projects WHERE id=$1 AND deleted_at IS NULL"#,
        id
    )
    .fetch_optional(pool)
    .await
}

pub struct IssueDoc {
    pub id: i64,
    pub project_id: i64,
    pub iid: i64,
    pub title: String,
    pub description: String,
    pub state: String,
    pub confidential: bool,
    pub author_id: i64,
    pub assignees: Vec<i64>,
    pub internal: bool,
    pub namespaces: Vec<i64>,
    pub updated_at: i64,
}

/// An issue of a live project with issues enabled.
pub async fn issue_doc(pool: &PgPool, id: i64) -> Result<Option<IssueDoc>> {
    sqlx::query_as!(
        IssueDoc,
        r#"SELECT i.id,i.project_id,i.iid,i.title,i.description_md AS description,i.state,i.confidential,
        i.author_id,(SELECT coalesce(array_agg(a.user_id),'{}') FROM issue_assignees a WHERE a.issue_id=i.id) AS "assignees!",
        p.visibility='internal' AS "internal!",namespace_ancestors(p.namespace_id) AS "namespaces!",
        extract(epoch FROM i.updated_at)::bigint AS "updated_at!"
        FROM issues i JOIN projects p ON p.id=i.project_id
        WHERE i.id=$1 AND p.deleted_at IS NULL AND p.issues_enabled"#,
        id
    )
    .fetch_optional(pool)
    .await
}

pub struct MrDoc {
    pub id: i64,
    pub project_id: i64,
    pub iid: i64,
    pub title: String,
    pub description: String,
    pub state: String,
    pub author_id: i64,
    pub source_branch: String,
    pub target_branch: String,
    pub internal: bool,
    pub namespaces: Vec<i64>,
    pub updated_at: i64,
}

pub async fn mr_doc(pool: &PgPool, id: i64) -> Result<Option<MrDoc>> {
    sqlx::query_as!(
        MrDoc,
        r#"SELECT m.id,m.project_id,m.iid,m.title,m.description_md AS description,m.state,m.author_id,
        m.source_branch,m.target_branch,p.visibility='internal' AS "internal!",
        namespace_ancestors(p.namespace_id) AS "namespaces!",extract(epoch FROM m.updated_at)::bigint AS "updated_at!"
        FROM merge_requests m JOIN projects p ON p.id=m.project_id
        WHERE m.id=$1 AND p.deleted_at IS NULL AND p.mrs_enabled"#,
        id
    )
    .fetch_optional(pool)
    .await
}

pub struct UserDoc {
    pub id: i64,
    pub username: String,
    pub name: String,
}

/// Active accounts only: blocked and pending users are not searchable.
pub async fn user_doc(pool: &PgPool, id: i64) -> Result<Option<UserDoc>> {
    sqlx::query_as!(
        UserDoc,
        r#"SELECT id,username::text AS "username!",name FROM users WHERE id=$1 AND state='active'"#,
        id
    )
    .fetch_optional(pool)
    .await
}

pub struct CodeProject {
    pub id: i64,
    pub default_branch: String,
    pub internal: bool,
    pub namespaces: Vec<i64>,
    pub indexed_sha: Option<String>,
}

pub async fn code_project(pool: &PgPool, id: i64) -> Result<Option<CodeProject>> {
    sqlx::query_as!(
        CodeProject,
        r#"SELECT p.id,p.default_branch,p.visibility='internal' AS "internal!",
        namespace_ancestors(p.namespace_id) AS "namespaces!",
        (SELECT s.indexed_sha FROM search_code_state s WHERE s.project_id=p.id) AS indexed_sha
        FROM projects p WHERE p.id=$1 AND p.deleted_at IS NULL"#,
        id
    )
    .fetch_optional(pool)
    .await
}

pub async fn set_code_state(
    pool: &PgPool,
    project: i64,
    sha: Option<&str>,
    files: i32,
    bytes: i64,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO search_code_state(project_id,indexed_sha,files,bytes) VALUES($1,$2,$3,$4)
        ON CONFLICT(project_id) DO UPDATE SET indexed_sha=EXCLUDED.indexed_sha,files=EXCLUDED.files,
        bytes=EXCLUDED.bytes,indexed_at=now()",
        project,
        sha,
        files,
        bytes
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn clear_code_state(pool: &PgPool, project: i64) -> Result<()> {
    sqlx::query!("DELETE FROM search_code_state WHERE project_id=$1", project)
        .execute(pool)
        .await?;
    Ok(())
}

pub struct CodeState {
    pub indexed_sha: Option<String>,
    pub files: i32,
    pub bytes: i64,
}

pub async fn code_state(pool: &PgPool, project: i64) -> Result<Option<CodeState>> {
    sqlx::query_as!(
        CodeState,
        "SELECT indexed_sha,files,bytes FROM search_code_state WHERE project_id=$1",
        project
    )
    .fetch_optional(pool)
    .await
}

// ---------------------------------------------------------------------------------------
// Access.

/// The viewer's direct grants: namespaces of the groups and the projects they are a
/// member of, at Guest (any role) and at Reporter or higher.
#[derive(Clone, Debug, Default)]
pub struct Grants {
    pub guest_namespaces: Vec<i64>,
    pub guest_projects: Vec<i64>,
    pub reporter_namespaces: Vec<i64>,
    pub reporter_projects: Vec<i64>,
}

/// At most `cap` memberships are read (a membership beyond the cap only makes results
/// missing, never visible).
pub async fn grants(pool: &PgPool, viewer: i64, cap: i64) -> Result<Grants> {
    let rows = sqlx::query!(
        r#"SELECT 'group' AS "kind!",g.namespace_id AS "id!",m.access_level AS "level!" FROM members m
        JOIN groups g ON g.id=m.source_id AND g.deleted_at IS NULL
        WHERE m.user_id=$1 AND m.source_type='group' AND (m.expires_at IS NULL OR m.expires_at>now())
        UNION ALL
        SELECT 'project',m.source_id,m.access_level FROM members m
        WHERE m.user_id=$1 AND m.source_type='project' AND (m.expires_at IS NULL OR m.expires_at>now())
        LIMIT $2"#,
        viewer,
        cap
    )
    .fetch_all(pool)
    .await?;
    let mut g = Grants::default();
    for r in rows {
        let group = r.kind == "group";
        if r.level >= 10 {
            if group {
                g.guest_namespaces.push(r.id);
            } else {
                g.guest_projects.push(r.id);
            }
        }
        if r.level >= 20 {
            if group {
                g.reporter_namespaces.push(r.id);
            } else {
                g.reporter_projects.push(r.id);
            }
        }
    }
    Ok(g)
}

pub struct ProjectHit {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub full_path: String,
    pub description: String,
    pub visibility: String,
    pub default_branch: String,
    pub archived: bool,
}

/// The projects among `ids` that `viewer` can read.
pub async fn visible_projects(pool: &PgPool, viewer: i64, ids: &[i64]) -> Result<Vec<ProjectHit>> {
    sqlx::query_as!(
        ProjectHit,
        r#"SELECT id,name,path::text AS "path!",full_path::text AS "full_path!",description,visibility,
        default_branch,archived_at IS NOT NULL AS "archived!"
        FROM projects WHERE id=ANY($2) AND deleted_at IS NULL
        AND (visibility='internal' OR effective_level($1,namespace_id,id)>=10)"#,
        viewer,
        ids
    )
    .fetch_all(pool)
    .await
}

pub struct IssueHit {
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
    pub project_path: String,
    pub title: String,
    pub state: String,
    pub confidential: bool,
    pub author_id: i64,
    pub author_username: String,
    pub author_name: String,
    pub author_avatar_path: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// The issues among `ids` that `viewer` can read (confidentiality included).
pub async fn visible_issues(pool: &PgPool, viewer: i64, ids: &[i64]) -> Result<Vec<IssueHit>> {
    sqlx::query_as!(
        IssueHit,
        r#"SELECT i.id,i.iid,i.project_id,p.full_path::text AS "project_path!",i.title,i.state,i.confidential,
        i.author_id,u.username::text AS "author_username!",u.name AS author_name,u.avatar_path AS author_avatar_path,
        utc_time(i.created_at) AS "created_at!",utc_time(i.updated_at) AS "updated_at!"
        FROM issues i JOIN projects p ON p.id=i.project_id JOIN users u ON u.id=i.author_id
        WHERE i.id=ANY($2) AND issue_visible($1,i.id)"#,
        viewer,
        ids
    )
    .fetch_all(pool)
    .await
}

pub struct MrHit {
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
    pub project_path: String,
    pub title: String,
    pub state: String,
    pub draft: bool,
    pub source_branch: String,
    pub target_branch: String,
    pub author_id: i64,
    pub author_username: String,
    pub author_name: String,
    pub author_avatar_path: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

pub async fn visible_mrs(pool: &PgPool, viewer: i64, ids: &[i64]) -> Result<Vec<MrHit>> {
    sqlx::query_as!(
        MrHit,
        r#"SELECT m.id,m.iid,m.project_id,p.full_path::text AS "project_path!",m.title,m.state,m.draft,
        m.source_branch,m.target_branch,m.author_id,u.username::text AS "author_username!",u.name AS author_name,u.avatar_path AS author_avatar_path,
        utc_time(m.created_at) AS "created_at!",utc_time(m.updated_at) AS "updated_at!"
        FROM merge_requests m JOIN projects p ON p.id=m.project_id JOIN users u ON u.id=m.author_id
        WHERE m.id=ANY($2) AND mr_visible($1,m.id)"#,
        viewer,
        ids
    )
    .fetch_all(pool)
    .await
}

pub struct UserHit {
    pub id: i64,
    pub username: String,
    pub name: String,
    pub has_avatar: bool,
}

/// Active accounts among `ids`.
pub async fn visible_users(pool: &PgPool, ids: &[i64]) -> Result<Vec<UserHit>> {
    sqlx::query_as!(
        UserHit,
        r#"SELECT id,username::text AS "username!",name,
        EXISTS (SELECT 1 FROM user_avatars a WHERE a.user_id=users.id) AS "has_avatar!"
        FROM users WHERE id=ANY($1) AND state='active'"#,
        ids
    )
    .fetch_all(pool)
    .await
}

pub struct CodeAccess {
    pub id: i64,
    pub full_path: String,
    pub default_branch: String,
}

/// The projects among `ids` whose code `viewer` can read (Reporter, or any signed-in user
/// of an internal project).
pub async fn readable_code(pool: &PgPool, viewer: i64, ids: &[i64]) -> Result<Vec<CodeAccess>> {
    sqlx::query_as!(
        CodeAccess,
        r#"SELECT id,full_path::text AS "full_path!",default_branch FROM projects
        WHERE id=ANY($2) AND deleted_at IS NULL
        AND (visibility='internal' OR effective_level($1,namespace_id,id)>=20)"#,
        viewer,
        ids
    )
    .fetch_all(pool)
    .await
}

//! Project and group milestones with per-owner iids and viewer-aware progress counts.
use crate::labels::Owner;
use sqlx::{PgPool, Result};

pub struct Milestone {
    pub id: i64,
    pub iid: i64,
    pub project_id: Option<i64>,
    pub group_id: Option<i64>,
    pub title: String,
    pub description: String,
    pub state: String,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub expired: bool,
}

/// Milestones of `owner`, plus those of its ancestor groups when `namespace_id` is given
/// (the project's namespace, or the group's own namespace).
pub async fn list(
    pool: &PgPool,
    owner: Owner,
    ancestors_of: Option<i64>,
    state: Option<&str>,
    search: Option<&str>,
    after: i64,
    limit: i64,
) -> Result<Vec<Milestone>> {
    let (project, group) = owner.ids();
    sqlx::query_as!(
        Milestone,
        r#"SELECT id,iid,project_id,group_id,title,description,state,
        to_char(start_date,'YYYY-MM-DD') AS start_date,to_char(due_date,'YYYY-MM-DD') AS due_date,
        to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
        coalesce(due_date<current_date,false) AS "expired!"
        FROM milestones
        WHERE (project_id=$1 OR group_id=$2
            OR ($3::bigint IS NOT NULL AND group_id=ANY((SELECT ancestor_group_ids($3))::bigint[])))
        AND ($4::text IS NULL OR state=$4) AND ($5::text IS NULL OR title ILIKE $5)
        AND id>$6 ORDER BY id LIMIT $7"#,
        project,
        group,
        ancestors_of,
        state,
        search,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

/// A milestone owned by `owner`, or by one of its ancestor groups when `ancestors_of`
/// holds the owner's namespace.
pub async fn get(
    pool: &PgPool,
    owner: Owner,
    ancestors_of: Option<i64>,
    id: i64,
) -> Result<Option<Milestone>> {
    let (project, group) = owner.ids();
    sqlx::query_as!(
        Milestone,
        r#"SELECT id,iid,project_id,group_id,title,description,state,
        to_char(start_date,'YYYY-MM-DD') AS start_date,to_char(due_date,'YYYY-MM-DD') AS due_date,
        to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
        coalesce(due_date<current_date,false) AS "expired!"
        FROM milestones WHERE id=$4 AND (project_id=$1 OR group_id=$2
            OR ($3::bigint IS NOT NULL AND group_id=ANY((SELECT ancestor_group_ids($3))::bigint[])))"#,
        project,
        group,
        ancestors_of,
        id
    )
    .fetch_optional(pool)
    .await
}

pub struct Summary {
    pub id: i64,
    pub iid: i64,
    pub title: String,
    pub state: String,
    pub due_date: Option<String>,
    pub project_id: Option<i64>,
    pub group_id: Option<i64>,
}

/// Summaries for milestones embedded in issue payloads.
pub async fn by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<Summary>> {
    sqlx::query_as!(
        Summary,
        "SELECT id,iid,title,state,to_char(due_date,'YYYY-MM-DD') AS due_date,project_id,group_id
        FROM milestones WHERE id=ANY($1)",
        ids
    )
    .fetch_all(pool)
    .await
}

pub struct Changes<'a> {
    pub title: Option<&'a str>,
    pub description: Option<&'a str>,
    /// `Some(None)` clears the date.
    pub start_date: Option<Option<&'a str>>,
    pub due_date: Option<Option<&'a str>>,
    pub state: Option<&'a str>,
}

pub async fn create(
    pool: &PgPool,
    owner: Owner,
    title: &str,
    description: &str,
    start_date: Option<&str>,
    due_date: Option<&str>,
) -> Result<Milestone> {
    let (project, group) = owner.ids();
    let kind = "milestones";
    sqlx::query_as!(
        Milestone,
        r#"INSERT INTO milestones(project_id,group_id,iid,title,description,start_date,due_date)
        VALUES($1,$2,next_iid($3,$1,$2),$4,$5,$6::text::date,$7::text::date)
        RETURNING id,iid,project_id,group_id,title,description,state,
        to_char(start_date,'YYYY-MM-DD') AS start_date,to_char(due_date,'YYYY-MM-DD') AS due_date,
        to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
        coalesce(due_date<current_date,false) AS "expired!""#,
        project,
        group,
        kind,
        title,
        description,
        start_date,
        due_date
    )
    .fetch_one(pool)
    .await
}

/// Update a milestone owned directly by `owner`.
pub async fn update(
    pool: &PgPool,
    owner: Owner,
    id: i64,
    c: &Changes<'_>,
) -> Result<Option<Milestone>> {
    let (project, group) = owner.ids();
    sqlx::query_as!(
        Milestone,
        r#"UPDATE milestones SET title=coalesce($4,title),description=coalesce($5,description),
        start_date=CASE WHEN $6 THEN $7::text::date ELSE start_date END,
        due_date=CASE WHEN $8 THEN $9::text::date ELSE due_date END,
        state=coalesce($10,state),updated_at=now()
        WHERE id=$3 AND project_id IS NOT DISTINCT FROM $1 AND group_id IS NOT DISTINCT FROM $2
        RETURNING id,iid,project_id,group_id,title,description,state,
        to_char(start_date,'YYYY-MM-DD') AS start_date,to_char(due_date,'YYYY-MM-DD') AS due_date,
        to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
        coalesce(due_date<current_date,false) AS "expired!""#,
        project,
        group,
        id,
        c.title,
        c.description,
        c.start_date.is_some(),
        c.start_date.flatten(),
        c.due_date.is_some(),
        c.due_date.flatten(),
        c.state
    )
    .fetch_optional(pool)
    .await
}

/// Delete a milestone owned directly by `owner`; its issues lose the milestone.
pub async fn delete(pool: &PgPool, owner: Owner, id: i64) -> Result<bool> {
    let (project, group) = owner.ids();
    Ok(sqlx::query!(
        "DELETE FROM milestones WHERE id=$3 AND project_id IS NOT DISTINCT FROM $1 AND group_id IS NOT DISTINCT FROM $2",
        project,
        group,
        id
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub struct Progress {
    pub milestone_id: i64,
    pub opened: i64,
    pub closed: i64,
}

/// Open and closed issue counts per milestone, counting only issues `viewer` can see.
/// The access level is computed once per project, not per issue.
pub async fn progress(pool: &PgPool, viewer: i64, milestones: &[i64]) -> Result<Vec<Progress>> {
    sqlx::query_as!(
        Progress,
        r#"WITH p AS (
            SELECT pr.id,pr.visibility,effective_level($1,pr.namespace_id,pr.id) AS level
            FROM projects pr WHERE pr.deleted_at IS NULL AND pr.issues_enabled
            AND pr.id IN (SELECT DISTINCT project_id FROM issues WHERE milestone_id=ANY($2)))
        SELECT i.milestone_id AS "milestone_id!",
        count(*) FILTER (WHERE i.state='opened') AS "opened!",
        count(*) FILTER (WHERE i.state='closed') AS "closed!"
        FROM issues i JOIN p ON p.id=i.project_id
        WHERE i.milestone_id=ANY($2) AND (p.level>=10 OR p.visibility='internal')
        AND (NOT i.confidential OR p.level>=20 OR i.author_id=$1
             OR EXISTS(SELECT 1 FROM issue_assignees a WHERE a.issue_id=i.id AND a.user_id=$1))
        GROUP BY i.milestone_id"#,
        viewer,
        milestones
    )
    .fetch_all(pool)
    .await
}

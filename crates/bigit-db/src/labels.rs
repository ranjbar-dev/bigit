//! Project and group labels. Projects see their own labels plus those of every ancestor
//! group; groups see their own plus their ancestors'.
use sqlx::{PgPool, Result};

/// The project or group a label or milestone belongs to.
#[derive(Clone, Copy)]
pub enum Owner {
    Project(i64),
    Group(i64),
}
impl Owner {
    pub fn ids(self) -> (Option<i64>, Option<i64>) {
        match self {
            Self::Project(id) => (Some(id), None),
            Self::Group(id) => (None, Some(id)),
        }
    }
}

pub struct Label {
    pub id: i64,
    pub title: String,
    pub color: String,
    pub description: String,
    pub project_id: Option<i64>,
    pub group_id: Option<i64>,
}

/// Labels visible from a project or group (`namespace_id` is the project's namespace, or
/// the group's own namespace), keyset-paginated by id.
pub async fn list(
    pool: &PgPool,
    owner: Owner,
    namespace_id: i64,
    search: Option<&str>,
    after: i64,
    limit: i64,
    groups: Option<&[i64]>,
) -> Result<Vec<Label>> {
    let (project, _) = owner.ids();
    sqlx::query_as!(
        Label,
        "SELECT id,title,color,description,project_id,group_id FROM labels
        WHERE (project_id=$1 OR (group_id=ANY((SELECT ancestor_group_ids($2))::bigint[])
            AND ($6::bigint[] IS NULL OR group_id=ANY($6))))
        AND id>$3 AND ($4::text IS NULL OR title ILIKE $4) ORDER BY id LIMIT $5",
        project,
        namespace_id,
        after,
        search,
        limit,
        groups
    )
    .fetch_all(pool)
    .await
}

pub async fn create(
    pool: &PgPool,
    owner: Owner,
    title: &str,
    color: &str,
    description: &str,
) -> Result<Label> {
    let (project, group) = owner.ids();
    sqlx::query_as!(
        Label,
        "INSERT INTO labels(project_id,group_id,title,color,description) VALUES($1,$2,$3,$4,$5)
        RETURNING id,title,color,description,project_id,group_id",
        project,
        group,
        title,
        color,
        description
    )
    .fetch_one(pool)
    .await
}

/// Update a label owned directly by `owner`.
pub async fn update(
    pool: &PgPool,
    owner: Owner,
    id: i64,
    title: Option<&str>,
    color: Option<&str>,
    description: Option<&str>,
) -> Result<Option<Label>> {
    let (project, group) = owner.ids();
    sqlx::query_as!(
        Label,
        "UPDATE labels SET title=coalesce($4,title),color=coalesce($5,color),
        description=coalesce($6,description),updated_at=now()
        WHERE id=$3 AND project_id IS NOT DISTINCT FROM $1 AND group_id IS NOT DISTINCT FROM $2
        RETURNING id,title,color,description,project_id,group_id",
        project,
        group,
        id,
        title,
        color,
        description
    )
    .fetch_optional(pool)
    .await
}

/// Delete a label owned directly by `owner`; its links go with it.
pub async fn delete(pool: &PgPool, owner: Owner, id: i64) -> Result<bool> {
    let (project, group) = owner.ids();
    Ok(sqlx::query!(
        "DELETE FROM labels WHERE id=$3 AND project_id IS NOT DISTINCT FROM $1 AND group_id IS NOT DISTINCT FROM $2",
        project,
        group,
        id
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

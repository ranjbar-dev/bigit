//! Project lifecycle transitions, including owner rechecks after row locks.
use super::Project;
use sqlx::{PgPool, Result};

pub enum Change {
    Update {
        name: Option<String>,
        path: Option<String>,
        visibility: Option<String>,
    },
    Transfer(i64),
    Archive(bool),
    Delete,
    Restore,
}

pub enum Outcome {
    Applied(Project),
    Hidden,
    Conflict,
}

pub async fn redirect(pool: &PgPool, path: &str) -> Result<Option<i64>> {
    Ok(sqlx::query!(
        "SELECT target_id FROM redirect_routes
         WHERE target_type='project' AND source_path=$1::text::citext",
        path
    )
    .fetch_optional(pool)
    .await?
    .map(|r| r.target_id))
}

pub async fn restorable(pool: &PgPool, viewer: i64, id: i64) -> Result<Option<i16>> {
    Ok(sqlx::query!(
        r#"SELECT effective_level($1,namespace_id,id) AS "level!"
        FROM projects WHERE id=$2 AND deleted_at>now()-interval '7 days'"#,
        viewer,
        id
    )
    .fetch_optional(pool)
    .await?
    .map(|r| r.level))
}

pub async fn apply(pool: &PgPool, viewer: i64, id: i64, change: Change) -> Result<Outcome> {
    let mut tx = pool.begin().await?;
    let restoring = matches!(change, Change::Restore);
    let deleting = matches!(change, Change::Delete);
    let Some(before) = sqlx::query!(
        r#"SELECT namespace_id,name,path::text AS "path!",full_path::text AS "full_path!",visibility,default_branch,
        (archived_at IS NOT NULL) AS "archived!" FROM projects WHERE id=$1 AND
        (CASE WHEN $2 THEN deleted_at>now()-interval '7 days' ELSE deleted_at IS NULL END)
        FOR UPDATE"#,
        id,restoring
    ).fetch_optional(&mut *tx).await? else {
        return Ok(Outcome::Hidden)
    };
    let destination = match change {
        Change::Transfer(ns) => ns,
        _ => before.namespace_id,
    };
    // Membership updates take a write lock on the relevant group. Lock all
    // ancestors in a stable order so inherited ownership cannot change mid-move.
    sqlx::query!("WITH RECURSIVE lineage AS (
        SELECT id,parent_id FROM namespaces WHERE id IN ($1,$2)
        UNION SELECT n.id,n.parent_id FROM namespaces n JOIN lineage l ON n.id=l.parent_id)
        SELECT g.id FROM groups g JOIN lineage l ON g.namespace_id=l.id ORDER BY g.id FOR SHARE OF g",
        before.namespace_id,destination).fetch_all(&mut *tx).await?;
    let Some(parent) = sqlx::query!(
        r#"SELECT n.full_path::text AS "full_path!" FROM namespaces n JOIN groups g ON g.namespace_id=n.id
        WHERE n.id=$1 AND g.deleted_at IS NULL AND effective_level($2,$3,$4)=50
        AND (NOT $5 OR effective_level($2,n.id,NULL)=50) FOR SHARE OF n"#,
        destination,viewer,before.namespace_id,id,matches!(change,Change::Transfer(_))
    ).fetch_optional(&mut *tx).await? else {
        return Ok(Outcome::Hidden)
    };
    if before.archived && matches!(change, Change::Update { .. } | Change::Transfer(_)) {
        return Ok(Outcome::Conflict);
    }
    let mut next = Project {
        default_branch: before.default_branch.clone(),
        namespace_id: destination,
        id,
        name: before.name.clone(),
        full_path: before.full_path.clone(),
        visibility: before.visibility.clone(),
        archived: before.archived,
        level: 50,
    };
    let mut segment = before.path;
    let action = match change {
        Change::Update {
            name,
            path,
            visibility,
        } => {
            if let Some(name) = name {
                next.name = name
            }
            if let Some(path) = path {
                segment = path
            }
            if let Some(visibility) = visibility {
                next.visibility = visibility
            }
            "project.update"
        }
        Change::Transfer(ns) => {
            if ns == before.namespace_id {
                return Ok(Outcome::Conflict);
            }
            "project.transfer"
        }
        Change::Archive(archived) => {
            next.archived = archived;
            if archived {
                "project.archive"
            } else {
                "project.unarchive"
            }
        }
        Change::Delete => "project.delete",
        Change::Restore => "project.restore",
    };
    next.full_path = format!("{}/{segment}", parent.full_path);
    if before.full_path != next.full_path {
        // Match unique_route()'s path lock. No concurrent create may claim the
        // old path between the rename and publication of the permanent alias.
        sqlx::query!(
            "SELECT 1 AS locked FROM
                pg_advisory_xact_lock(hashtextextended(least($1::text,$2::text),0)),
                pg_advisory_xact_lock(hashtextextended(greatest($1::text,$2::text),0)) AS second",
            &before.full_path,
            &next.full_path
        )
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query!("INSERT INTO redirect_routes(source_path,target_type,target_id) VALUES($1::text,'project',$2)",
            &before.full_path,id).execute(&mut *tx).await?;
    }
    sqlx::query!("UPDATE projects SET namespace_id=$2,name=$3,path=$4::text,full_path=$5::text,visibility=$6,
         archived_at=CASE WHEN $7 THEN coalesce(archived_at,now()) END,
         deleted_at=CASE WHEN $8 THEN now() END,updated_at=now() WHERE id=$1",
         id,destination,&next.name,&segment,&next.full_path,&next.visibility,next.archived,deleting)
         .execute(&mut *tx).await?;
    let details = serde_json::json!({
        "old_path":before.full_path,"new_path":next.full_path,
        "old_name":before.name,"new_name":next.name,
        "old_visibility":before.visibility,"new_visibility":next.visibility,
        "old_namespace_id":before.namespace_id,"new_namespace_id":destination
    });
    sqlx::query!("INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details) VALUES ($1,$2,'project',$3,$4)",
        viewer,action,id,details).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Outcome::Applied(next))
}

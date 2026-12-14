//! Group lifecycle: settings, rename and transfer (with permanent redirects for the group,
//! its subgroups and projects), soft delete of the whole subtree, and restore within 7
//! days. Every change rechecks Owner after taking the row locks and is audited in the same
//! transaction.
use sqlx::{PgPool, Result};

pub enum GroupChange {
    Update {
        name: Option<String>,
        path: Option<String>,
        description: Option<String>,
        visibility: Option<String>,
    },
    /// To another group's namespace, or top level (`None`).
    Transfer(Option<i64>),
    Delete,
    Restore,
}

pub enum GroupOutcome {
    Applied(i64),
    /// Missing, deleted (or not restorable), or the viewer is not an Owner.
    Hidden,
    /// The destination is not a group the viewer owns.
    Forbidden,
    /// Path taken, depth limit, a cycle, a visibility conflict, or a deleted parent.
    Conflict,
}

/// The group an old path redirects to.
pub async fn redirect(pool: &PgPool, path: &str) -> Result<Option<i64>> {
    sqlx::query_scalar!(
        "SELECT target_id FROM redirect_routes WHERE target_type='group' AND source_path=$1::text::citext",
        path
    )
    .fetch_optional(pool)
    .await
}

/// The viewer's level on a group subtree root, counting memberships of deleted groups
/// too (for restore): the group's own and its ancestors' memberships.
pub async fn restorable(pool: &PgPool, viewer: i64, id: i64) -> Result<Option<i16>> {
    sqlx::query_scalar!(
        r#"WITH RECURSIVE up AS (
            SELECT n.id,n.parent_id FROM groups g JOIN namespaces n ON n.id=g.namespace_id
            WHERE g.id=$2 AND g.deleted_at>now()-interval '7 days'
            UNION SELECT n.id,n.parent_id FROM namespaces n JOIN up ON n.id=up.parent_id)
        SELECT coalesce(max(m.access_level),0)::smallint AS "level!" FROM up
        JOIN groups g ON g.namespace_id=up.id
        JOIN members m ON m.source_type='group' AND m.source_id=g.id AND m.user_id=$1
          AND (m.expires_at IS NULL OR m.expires_at>now())
        HAVING EXISTS(SELECT 1 FROM groups x WHERE x.id=$2 AND x.deleted_at>now()-interval '7 days')"#,
        viewer,
        id
    )
    .fetch_optional(pool)
    .await
}

pub async fn apply(
    pool: &PgPool,
    viewer: i64,
    id: i64,
    change: GroupChange,
) -> Result<GroupOutcome> {
    let mut tx = pool.begin().await?;
    let restoring = matches!(change, GroupChange::Restore);
    let Some(before) = sqlx::query!(
        r#"SELECT g.namespace_id,g.name,g.description,g.visibility,g.deleted_at::text AS deleted,
        n.path::text AS "path!",n.full_path::text AS "full_path!",n.parent_id,n.depth
        FROM groups g JOIN namespaces n ON n.id=g.namespace_id
        WHERE g.id=$1 AND (CASE WHEN $2 THEN g.deleted_at>now()-interval '7 days' ELSE g.deleted_at IS NULL END)
        FOR UPDATE OF g,n"#,
        id,
        restoring
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(GroupOutcome::Hidden);
    };
    // Owner, rechecked under the lock (restore counts memberships of the deleted subtree).
    let level = if restoring {
        restorable(pool, viewer, id).await?.unwrap_or(0)
    } else {
        sqlx::query_scalar!(
            r#"SELECT effective_level($1,$2,NULL) AS "l!""#,
            viewer,
            before.namespace_id
        )
        .fetch_one(&mut *tx)
        .await?
    };
    if level < 50 {
        return Ok(GroupOutcome::Hidden);
    }
    let mut name = before.name.clone();
    let mut description = before.description.clone();
    let mut visibility = before.visibility.clone();
    let mut segment = before.path.clone();
    let mut parent = before.parent_id;
    let action = match change {
        GroupChange::Update {
            name: n,
            path: p,
            description: d,
            visibility: v,
        } => {
            name = n.unwrap_or(name);
            description = d.unwrap_or(description);
            visibility = v.unwrap_or(visibility);
            segment = p.unwrap_or(segment);
            "group.update"
        }
        GroupChange::Transfer(to) => {
            if to == before.parent_id {
                return Ok(GroupOutcome::Conflict);
            }
            parent = to;
            "group.transfer"
        }
        GroupChange::Delete => "group.delete",
        GroupChange::Restore => "group.restore",
    };
    // The new parent: a live group the viewer owns, outside this subtree.
    let (parent_path, parent_depth, parent_visibility) = match parent {
        None => (None, 0i16, None),
        Some(ns) => {
            let Some(row) = sqlx::query!(
                r#"SELECT n.full_path::text AS "full_path!",n.depth,g.visibility,
                effective_level($2,n.id,NULL) AS "level!",
                EXISTS(WITH RECURSIVE up AS (SELECT id,parent_id FROM namespaces WHERE id=$1
                    UNION SELECT x.id,x.parent_id FROM namespaces x JOIN up ON x.id=up.parent_id)
                  SELECT 1 FROM up WHERE id=$3) AS "inside!"
                FROM namespaces n JOIN groups g ON g.namespace_id=n.id
                WHERE n.id=$1 AND g.deleted_at IS NULL FOR SHARE OF n"#,
                ns,
                viewer,
                before.namespace_id
            )
            .fetch_optional(&mut *tx)
            .await?
            else {
                return Ok(if restoring {
                    GroupOutcome::Conflict
                } else {
                    GroupOutcome::Forbidden
                });
            };
            if row.inside {
                return Ok(GroupOutcome::Conflict);
            }
            if matches!(action, "group.transfer") && row.level < 50 {
                return Ok(GroupOutcome::Forbidden);
            }
            (Some(row.full_path), row.depth, Some(row.visibility))
        }
    };
    let full_path = match &parent_path {
        Some(p) => format!("{p}/{segment}"),
        None => segment.clone(),
    };
    let depth_shift = parent_depth + 1 - before.depth;
    let subtree = sqlx::query!(
        r#"SELECT coalesce(max(depth),0)::smallint AS "deepest!",
        bool_or(id<>$1 AND EXISTS(SELECT 1 FROM groups g WHERE g.namespace_id=namespaces.id
            AND g.deleted_at IS NULL AND g.visibility='internal')) AS "internal_groups!",
        bool_or(EXISTS(SELECT 1 FROM projects p WHERE p.namespace_id=namespaces.id
            AND p.deleted_at IS NULL AND p.visibility='internal')) AS "internal_projects!"
        FROM namespaces WHERE id=$1 OR left(full_path::text,length($2::text)+1)=$2::text||'/'"#,
        before.namespace_id,
        &before.full_path
    )
    .fetch_one(&mut *tx)
    .await?;
    // Depth stays within 10 levels; a group is never more visible than its parent, and
    // never less visible than what it contains.
    if subtree.deepest + depth_shift > 10
        || (visibility == "internal" && parent_visibility.as_deref() == Some("private"))
        || (visibility == "private" && (subtree.internal_groups || subtree.internal_projects))
    {
        return Ok(GroupOutcome::Conflict);
    }
    if before.full_path != full_path {
        sqlx::query!(
            "SELECT 1 AS locked FROM
                pg_advisory_xact_lock(hashtextextended(least($1::text,$2::text),0)),
                pg_advisory_xact_lock(hashtextextended(greatest($1::text,$2::text),0)) AS second",
            &before.full_path,
            &full_path
        )
        .fetch_one(&mut *tx)
        .await?;
        // Taking back old paths of the subtree (A -> B -> A) drops those aliases first.
        sqlx::query!(
            "DELETE FROM redirect_routes r
             WHERE (r.source_path=$1::text::citext OR left(r.source_path::text,length($1::text)+1)=$1::text||'/')
             AND ((r.target_type='group' AND r.target_id IN (
                    SELECT g.id FROM groups g JOIN namespaces n ON n.id=g.namespace_id
                    WHERE n.id=$2 OR left(n.full_path::text,length($3::text)+1)=$3::text||'/'))
               OR (r.target_type='project' AND r.target_id IN (
                    SELECT p.id FROM projects p WHERE left(p.full_path::text,length($3::text)+1)=$3::text||'/')))",
            &full_path,
            before.namespace_id,
            &before.full_path
        )
        .execute(&mut *tx)
        .await?;
        // Permanent aliases for every old path in the subtree.
        sqlx::query!(
            r#"INSERT INTO redirect_routes(source_path,target_type,target_id)
            SELECT n.full_path,'group',g.id FROM namespaces n JOIN groups g ON g.namespace_id=n.id
            WHERE n.id=$1 OR left(n.full_path::text,length($2::text)+1)=$2::text||'/'
            UNION ALL
            SELECT p.full_path,'project',p.id FROM projects p
            WHERE left(p.full_path::text,length($2::text)+1)=$2::text||'/'"#,
            before.namespace_id,
            &before.full_path
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            // The root's parent moves in the same statement: depth 1 iff no parent.
            "UPDATE namespaces SET full_path=($3::text||substr(full_path::text,length($2::text)+1))::citext,
             depth=depth+$4,parent_id=CASE WHEN id=$1 THEN $5 ELSE parent_id END,updated_at=now()
             WHERE id=$1 OR left(full_path::text,length($2::text)+1)=$2::text||'/'",
            before.namespace_id,
            &before.full_path,
            &full_path,
            depth_shift,
            parent
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            "UPDATE projects SET full_path=($2::text||substr(full_path::text,length($1::text)+1))::citext,updated_at=now()
             WHERE left(full_path::text,length($1::text)+1)=$1::text||'/'",
            &before.full_path,
            &full_path
        )
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query!(
        "UPDATE namespaces SET path=$2::text::citext,parent_id=$3,updated_at=now() WHERE id=$1",
        before.namespace_id,
        &segment,
        parent
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE groups SET name=$2,description=$3,visibility=$4,updated_at=now() WHERE id=$1",
        id,
        &name,
        &description,
        &visibility
    )
    .execute(&mut *tx)
    .await?;
    match action {
        // The subtree shares one deletion time, so restore brings back exactly it.
        "group.delete" => {
            sqlx::query!(
                "WITH t AS (SELECT now() AS at), sub AS (
                    SELECT id FROM namespaces WHERE id=$1 OR left(full_path::text,length($2::text)+1)=$2::text||'/'),
                 g AS (UPDATE groups SET deleted_at=(SELECT at FROM t),updated_at=now()
                    WHERE namespace_id IN (SELECT id FROM sub) AND deleted_at IS NULL RETURNING id)
                 UPDATE projects SET deleted_at=(SELECT at FROM t),updated_at=now()
                 WHERE namespace_id IN (SELECT id FROM sub) AND deleted_at IS NULL",
                before.namespace_id,
                &before.full_path
            )
            .execute(&mut *tx)
            .await?;
        }
        "group.restore" => {
            sqlx::query!(
                "WITH sub AS (
                    SELECT id FROM namespaces WHERE id=$1 OR left(full_path::text,length($2::text)+1)=$2::text||'/'),
                 g AS (UPDATE groups SET deleted_at=NULL,updated_at=now()
                    WHERE namespace_id IN (SELECT id FROM sub) AND deleted_at=$3::text::timestamptz RETURNING id)
                 UPDATE projects SET deleted_at=NULL,updated_at=now()
                 WHERE namespace_id IN (SELECT id FROM sub) AND deleted_at=$3::text::timestamptz",
                before.namespace_id,
                &before.full_path,
                before.deleted
            )
            .execute(&mut *tx)
            .await?;
        }
        _ => {}
    }
    let details = serde_json::json!({
        "old_path": before.full_path, "new_path": full_path,
        "old_name": before.name, "new_name": name,
        "old_visibility": before.visibility, "new_visibility": visibility,
        "old_parent_namespace_id": before.parent_id, "new_parent_namespace_id": parent,
        "description_changed": before.description != description,
    });
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details) VALUES($1,$2,'group',$3,$4)",
        viewer,
        action,
        id,
        details
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(GroupOutcome::Applied(id))
}

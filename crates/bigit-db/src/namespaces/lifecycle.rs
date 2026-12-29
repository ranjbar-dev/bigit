//! Project lifecycle transitions, including owner rechecks after row locks.
use super::{MergeSettings, Project};
use sqlx::{PgPool, Result};

pub enum Change {
    Update {
        name: Option<String>,
        path: Option<String>,
        visibility: Option<String>,
        merge: MergeSettings,
    },
    Transfer(i64),
    Archive(bool),
    Delete,
    Restore,
}

pub enum Outcome {
    Applied(Box<Project>),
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
        (archived_at IS NOT NULL) AS "archived!",merge_method,squash_option,only_merge_if_threads_resolved,
        reset_approvals_on_push,remove_source_branch_default,only_merge_if_pipeline_succeeds,
        allow_merge_on_skipped_pipeline,wiki_enabled,snippets_enabled,description,avatar_path FROM projects WHERE id=$1 AND
        (CASE WHEN $2 THEN deleted_at>now()-interval '7 days' ELSE deleted_at IS NULL END)
        FOR UPDATE"#,
        id,restoring
    ).fetch_optional(&mut *tx).await? else {
        return Ok(Outcome::Hidden)
    };
    let transferring = matches!(change, Change::Transfer(_));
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
        r#"SELECT n.full_path::text AS "full_path!",n.kind='user' AS "personal!"
        FROM namespaces n LEFT JOIN groups g ON g.namespace_id=n.id
        WHERE n.id=$1 AND (n.kind='user' OR (g.id IS NOT NULL AND g.deleted_at IS NULL))
        AND effective_level($2,$3,$4)=50
        AND (NOT $5 OR CASE n.kind WHEN 'user' THEN n.owner_user_id=$2
            ELSE effective_level($2,n.id,NULL)=50 END) FOR SHARE OF n"#,
        destination,
        viewer,
        before.namespace_id,
        id,
        transferring
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(Outcome::Hidden);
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
        merge_method: before.merge_method.clone(),
        squash_option: before.squash_option.clone(),
        only_merge_if_threads_resolved: before.only_merge_if_threads_resolved,
        reset_approvals_on_push: before.reset_approvals_on_push,
        remove_source_branch_default: before.remove_source_branch_default,
        only_merge_if_pipeline_succeeds: before.only_merge_if_pipeline_succeeds,
        allow_merge_on_skipped_pipeline: before.allow_merge_on_skipped_pipeline,
        wiki_enabled: before.wiki_enabled,
        snippets_enabled: before.snippets_enabled,
        description: before.description.clone(),
        avatar_path: before.avatar_path.clone(),
    };
    let mut merge_changes = None;
    let mut feature_changes = None;
    let mut segment = before.path;
    let action = match change {
        Change::Update {
            name,
            path,
            visibility,
            merge,
        } => {
            if !merge.is_empty() {
                merge_changes = Some(merge_details(&next, &merge));
                feature_changes = merge.has_features().then(|| feature_details(&next, &merge));
                apply_merge(&mut next, merge);
            }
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
         deleted_at=CASE WHEN $8 THEN now() END,merge_method=$9,squash_option=$10,
         only_merge_if_threads_resolved=$11,reset_approvals_on_push=$12,remove_source_branch_default=$13,
         only_merge_if_pipeline_succeeds=$14,allow_merge_on_skipped_pipeline=$15,
         wiki_enabled=$16,snippets_enabled=$17,updated_at=now() WHERE id=$1",
         id,destination,&next.name,&segment,&next.full_path,&next.visibility,next.archived,deleting,
         &next.merge_method,&next.squash_option,next.only_merge_if_threads_resolved,
         next.reset_approvals_on_push,next.remove_source_branch_default,
         next.only_merge_if_pipeline_succeeds,next.allow_merge_on_skipped_pipeline,
         next.wiki_enabled,next.snippets_enabled)
         .execute(&mut *tx).await?;
    if transferring && parent.personal {
        // The owner's role may have come from the group the project leaves.
        sqlx::query!(
            "INSERT INTO members(user_id,source_type,source_id,access_level) VALUES($1,'project',$2,50)
            ON CONFLICT(source_type,source_id,user_id)
            DO UPDATE SET access_level=50,expires_at=NULL,updated_at=now()",
            viewer,
            id
        )
        .execute(&mut *tx)
        .await?;
    }
    let mut details = serde_json::json!({
        "old_path":before.full_path,"new_path":next.full_path,
        "old_name":before.name,"new_name":next.name,
        "old_visibility":before.visibility,"new_visibility":next.visibility,
        "old_namespace_id":before.namespace_id,"new_namespace_id":destination
    });
    if let Some(merge) = merge_changes {
        details["merge_settings"] = merge;
    }
    if let Some(features) = feature_changes {
        details["features"] = features;
    }
    sqlx::query!("INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details) VALUES ($1,$2,'project',$3,$4)",
        viewer,action,id,details).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Outcome::Applied(Box::new(next)))
}

/// Old and new values of the merge request settings that `change` touches.
fn merge_details(current: &Project, change: &MergeSettings) -> serde_json::Value {
    let mut details = serde_json::Map::new();
    let mut put = |key: &str, old: serde_json::Value, new: serde_json::Value| {
        details.insert(key.to_owned(), serde_json::json!({"old": old, "new": new}));
    };
    if let Some(v) = &change.merge_method {
        put(
            "merge_method",
            current.merge_method.clone().into(),
            v.clone().into(),
        );
    }
    if let Some(v) = &change.squash_option {
        put(
            "squash_option",
            current.squash_option.clone().into(),
            v.clone().into(),
        );
    }
    if let Some(v) = change.only_merge_if_threads_resolved {
        put(
            "only_merge_if_threads_resolved",
            current.only_merge_if_threads_resolved.into(),
            v.into(),
        );
    }
    if let Some(v) = change.reset_approvals_on_push {
        put(
            "reset_approvals_on_push",
            current.reset_approvals_on_push.into(),
            v.into(),
        );
    }
    if let Some(v) = change.remove_source_branch_default {
        put(
            "remove_source_branch_default",
            current.remove_source_branch_default.into(),
            v.into(),
        );
    }
    if let Some(v) = change.only_merge_if_pipeline_succeeds {
        put(
            "only_merge_if_pipeline_succeeds",
            current.only_merge_if_pipeline_succeeds.into(),
            v.into(),
        );
    }
    if let Some(v) = change.allow_merge_on_skipped_pipeline {
        put(
            "allow_merge_on_skipped_pipeline",
            current.allow_merge_on_skipped_pipeline.into(),
            v.into(),
        );
    }
    serde_json::Value::Object(details)
}

/// Old and new values of the project features (wiki, snippets) that `change` touches.
fn feature_details(current: &Project, change: &MergeSettings) -> serde_json::Value {
    let mut details = serde_json::Map::new();
    for (key, old, new) in [
        ("wiki_enabled", current.wiki_enabled, change.wiki_enabled),
        (
            "snippets_enabled",
            current.snippets_enabled,
            change.snippets_enabled,
        ),
    ] {
        if let Some(new) = new {
            details.insert(key.to_owned(), serde_json::json!({"old": old, "new": new}));
        }
    }
    serde_json::Value::Object(details)
}

fn apply_merge(project: &mut Project, change: MergeSettings) {
    if let Some(v) = change.merge_method {
        project.merge_method = v;
    }
    if let Some(v) = change.squash_option {
        project.squash_option = v;
    }
    if let Some(v) = change.only_merge_if_threads_resolved {
        project.only_merge_if_threads_resolved = v;
    }
    if let Some(v) = change.reset_approvals_on_push {
        project.reset_approvals_on_push = v;
    }
    if let Some(v) = change.remove_source_branch_default {
        project.remove_source_branch_default = v;
    }
    if let Some(v) = change.only_merge_if_pipeline_succeeds {
        project.only_merge_if_pipeline_succeeds = v;
    }
    if let Some(v) = change.allow_merge_on_skipped_pipeline {
        project.allow_merge_on_skipped_pipeline = v;
    }
    if let Some(v) = change.wiki_enabled {
        project.wiki_enabled = v;
    }
    if let Some(v) = change.snippets_enabled {
        project.snippets_enabled = v;
    }
}

/// Change only the merge request settings, as a Maintainer or Owner (rechecked under the
/// row lock), with an audit event naming the old and new values.
pub async fn merge_settings(
    pool: &PgPool,
    viewer: i64,
    id: i64,
    change: MergeSettings,
) -> Result<Outcome> {
    let mut tx = pool.begin().await?;
    let Some(row) = sqlx::query!(
        r#"SELECT namespace_id,name,full_path::text AS "full_path!",visibility,default_branch,
        (archived_at IS NOT NULL) AS "archived!",merge_method,squash_option,only_merge_if_threads_resolved,
        reset_approvals_on_push,remove_source_branch_default,only_merge_if_pipeline_succeeds,
        allow_merge_on_skipped_pipeline,wiki_enabled,snippets_enabled,description,avatar_path,
        effective_level($2,namespace_id,id) AS "level!"
        FROM projects WHERE id=$1 AND deleted_at IS NULL FOR UPDATE"#,
        id,
        viewer
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(Outcome::Hidden);
    };
    if row.level < 40 {
        return Ok(Outcome::Hidden);
    }
    if row.archived {
        return Ok(Outcome::Conflict);
    }
    let mut next = Project {
        default_branch: row.default_branch,
        archived: false,
        id,
        namespace_id: row.namespace_id,
        name: row.name,
        full_path: row.full_path,
        visibility: row.visibility,
        level: row.level,
        merge_method: row.merge_method,
        squash_option: row.squash_option,
        only_merge_if_threads_resolved: row.only_merge_if_threads_resolved,
        reset_approvals_on_push: row.reset_approvals_on_push,
        remove_source_branch_default: row.remove_source_branch_default,
        only_merge_if_pipeline_succeeds: row.only_merge_if_pipeline_succeeds,
        allow_merge_on_skipped_pipeline: row.allow_merge_on_skipped_pipeline,
        wiki_enabled: row.wiki_enabled,
        snippets_enabled: row.snippets_enabled,
        description: row.description,
        avatar_path: row.avatar_path,
    };
    let features = change.has_features();
    let only_features = features
        && MergeSettings {
            wiki_enabled: None,
            snippets_enabled: None,
            ..change.clone()
        }
        .is_empty();
    let mut details = serde_json::json!({ "merge_settings": merge_details(&next, &change) });
    if features {
        details["features"] = feature_details(&next, &change);
    }
    let action = if only_features {
        "project.features"
    } else {
        "project.merge_settings"
    };
    apply_merge(&mut next, change);
    sqlx::query!(
        "UPDATE projects SET merge_method=$2,squash_option=$3,only_merge_if_threads_resolved=$4,
        reset_approvals_on_push=$5,remove_source_branch_default=$6,only_merge_if_pipeline_succeeds=$7,
        allow_merge_on_skipped_pipeline=$8,wiki_enabled=$9,snippets_enabled=$10,updated_at=now() WHERE id=$1",
        id,
        &next.merge_method,
        &next.squash_option,
        next.only_merge_if_threads_resolved,
        next.reset_approvals_on_push,
        next.remove_source_branch_default,
        next.only_merge_if_pipeline_succeeds,
        next.allow_merge_on_skipped_pipeline,
        next.wiki_enabled,
        next.snippets_enabled
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
        VALUES ($1,$4,'project',$2,$3)",
        viewer,
        id,
        details,
        action
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Outcome::Applied(Box::new(next)))
}

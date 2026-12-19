//! Repository transport authentication and transactional protected-ref storage.
use crate::namespaces::Project;
use serde_json::{Value, json};
use sqlx::{PgPool, Result};

/// Who a verified SSH public key acts as: a user's own key, or a deploy key's bot user
/// (`deploy_project` set: the key may only reach that project's repository).
pub struct SshPrincipal {
    pub user: i64,
    pub deploy_project: Option<i64>,
}

pub async fn ssh_user(pool: &PgPool, fingerprint: &str) -> Result<Option<SshPrincipal>> {
    sqlx::query_as!(
        SshPrincipal,
        r#"UPDATE ssh_keys k SET last_used_at=now()
        FROM users u WHERE u.id=coalesce(k.user_id,k.deploy_user_id) AND k.fingerprint_sha256=$1
          AND (k.expires_at IS NULL OR k.expires_at>now()) AND u.state='active'
          AND ((k.user_id IS NOT NULL AND NOT u.is_bot AND NOT enrollment_due(u.id))
            OR (k.deploy_user_id IS NOT NULL AND u.is_bot AND NOT u.is_admin
              AND EXISTS(SELECT 1 FROM projects p WHERE p.id=k.project_id AND p.deleted_at IS NULL)))
        RETURNING u.id AS user,k.project_id AS deploy_project"#,
        fingerprint
    )
    .fetch_optional(pool)
    .await
}

pub async fn password_allowed(pool: &PgPool, id: i64, password_hash: &str) -> Result<bool> {
    let result = sqlx::query!(
        "UPDATE users SET failed_attempts=0,updated_at=now() WHERE id=$1
        AND password_hash=$2 AND state='active' AND NOT is_bot AND NOT enrollment_due(id)
        AND (locked_until IS NULL OR locked_until<=now()) AND totp_enabled_at IS NULL
        AND NOT EXISTS (SELECT 1 FROM webauthn_credentials WHERE user_id=$1)",
        id,
        password_hash
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected() == 1)
}

/// Unauthenticated lookup for scoping a credential. Never disclose this ID or
/// redirect until project() has authorized the resolved user.
pub async fn project_id(pool: &PgPool, path: &str) -> Result<Option<i64>> {
    Ok(sqlx::query!(
        "SELECT id FROM projects WHERE deleted_at IS NULL AND
        (full_path=$1::text::citext OR id=(SELECT target_id FROM redirect_routes
         WHERE source_path=$1::text::citext AND target_type='project'))",
        path
    )
    .fetch_optional(pool)
    .await?
    .map(|r| r.id))
}

pub async fn project(
    pool: &PgPool,
    actor: i64,
    path: &str,
    write: bool,
) -> Result<Option<Project>> {
    let Some(id) = project_id(pool, path).await? else {
        return Ok(None);
    };
    access(pool, actor, id, write).await
}

/// `actor`'s Git access to project `id`. bigit-bot is never a member: it has Reporter
/// (read) or Developer (write) access only while a live AI job token of that project
/// exists, and the push hook narrows its writes to the task's `ai/` branch.
pub async fn access(pool: &PgPool, actor: i64, id: i64, write: bool) -> Result<Option<Project>> {
    let row=sqlx::query_as!(Project,r#"SELECT p.id,p.namespace_id,p.name,p.default_branch,
        p.full_path::text AS "full_path!",p.visibility,(p.archived_at IS NOT NULL) AS "archived!",
        (CASE WHEN u.is_bot AND u.id=ai_bot_id() THEN coalesce((SELECT max(CASE WHEN 'write_repository'=ANY(t.scopes)
          THEN 30 ELSE 20 END) FROM repository_tokens t JOIN ci_jobs j ON j.id=t.job_id
          WHERE t.project_id=p.id AND t.kind='ai_job' AND t.revoked_at IS NULL AND t.expires_at>now()
          AND j.status='running' AND j.cancel_requested_at IS NULL),0)
          ELSE effective_level($1,p.namespace_id,p.id) END)::smallint AS "level!",p.merge_method,p.squash_option,
        p.only_merge_if_threads_resolved,p.reset_approvals_on_push,p.remove_source_branch_default,
        p.only_merge_if_pipeline_succeeds,p.allow_merge_on_skipped_pipeline,p.wiki_enabled,p.snippets_enabled,p.description,p.avatar_path
        FROM projects p JOIN users u ON u.id=$1
        WHERE p.id=$2 AND p.deleted_at IS NULL AND u.state='active' AND (u.is_bot OR NOT enrollment_due(u.id))"#,actor,id)
        .fetch_optional(pool).await?;
    Ok(row.filter(|p| {
        if write {
            p.level >= 30 && !p.archived
        } else {
            p.visibility == "internal" || p.level >= 20
        }
    }))
}

pub async fn ai_bot(pool: &PgPool, id: i64) -> Result<bool> {
    Ok(sqlx::query!(
        r#"SELECT (is_bot AND username='bigit-bot') AS "ai!" FROM users WHERE id=$1"#,
        id
    )
    .fetch_one(pool)
    .await?
    .ai)
}

#[derive(Clone)]
pub struct Rule {
    pub id: i64,
    pub project_id: i64,
    pub kind: String,
    pub pattern: String,
    pub push_access_level: i16,
    pub merge_access_level: i16,
    pub allow_force_push: bool,
    pub allow_delete: bool,
    pub require_signed_commits: bool,
    pub required_approvals: i16,
    pub code_owner_approval: bool,
}

pub async fn rules(pool: &PgPool, id: i64, after: i64, limit: Option<i64>) -> Result<Vec<Rule>> {
    sqlx::query_as!(
        Rule,
        "SELECT id,project_id,kind,pattern,push_access_level,merge_access_level,
        allow_force_push,allow_delete,require_signed_commits,required_approvals,code_owner_approval
        FROM protected_refs WHERE project_id=$1 AND id>$2 ORDER BY id LIMIT $3",
        id,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

pub async fn change(
    pool: &PgPool,
    actor: i64,
    project: i64,
    id: Option<i64>,
    rule: Option<Rule>,
) -> Result<Option<i64>> {
    let mut tx = pool.begin().await?;
    let Some(row) = sqlx::query!(
        "SELECT namespace_id FROM projects WHERE id=$1 AND deleted_at IS NULL
        AND archived_at IS NULL FOR UPDATE",
        project
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    if sqlx::query!(
        "SELECT effective_level($1,$2,$3) AS level",
        actor,
        row.namespace_id,
        project
    )
    .fetch_one(&mut *tx)
    .await?
    .level
    .unwrap_or(0)
        < 40
    {
        return Ok(None);
    }
    let before = if let Some(id) = id {
        let Some(previous) = sqlx::query!(
            "SELECT to_jsonb(r) AS data FROM protected_refs r
            WHERE project_id=$1 AND id=$2 FOR UPDATE",
            project,
            id
        )
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(None);
        };
        previous.data
    } else {
        None
    };
    let (id, action) = match (id, rule) {
        (None, Some(r)) => {
            let added=sqlx::query!("INSERT INTO protected_refs(project_id,kind,pattern,push_access_level,merge_access_level,
                allow_force_push,allow_delete,require_signed_commits,required_approvals,code_owner_approval)
                VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) RETURNING id",
                project,r.kind,r.pattern,r.push_access_level,r.merge_access_level,r.allow_force_push,r.allow_delete,
                r.require_signed_commits,r.required_approvals,r.code_owner_approval).fetch_one(&mut *tx).await?;
            (added.id, "protected_ref.create")
        }
        (Some(id), Some(r)) => {
            sqlx::query!("UPDATE protected_refs SET kind=$3,pattern=$4,push_access_level=$5,merge_access_level=$6,
                allow_force_push=$7,allow_delete=$8,require_signed_commits=$9,required_approvals=$10,
                code_owner_approval=$11,updated_at=now() WHERE project_id=$1 AND id=$2",
                project,id,r.kind,r.pattern,r.push_access_level,r.merge_access_level,r.allow_force_push,r.allow_delete,
                r.require_signed_commits,r.required_approvals,r.code_owner_approval).execute(&mut *tx).await?;
            (id, "protected_ref.update")
        }
        (Some(id), None) => {
            sqlx::query!(
                "DELETE FROM protected_refs WHERE project_id=$1 AND id=$2",
                project,
                id
            )
            .execute(&mut *tx)
            .await?;
            (id, "protected_ref.delete")
        }
        (None, None) => return Ok(None),
    };
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
        VALUES($1,$2,'project',$3,jsonb_build_object('rule_id',$4::bigint,'previous',$5::jsonb,
        'current',(SELECT to_jsonb(r) FROM protected_refs r WHERE project_id=$3 AND id=$4)))",
        actor,
        action,
        project,
        id,
        before
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(id))
}

pub async fn pushed(pool: &PgPool, project: i64, actor: i64, updates: Value) -> Result<()> {
    let mut tx = pool.begin().await?;
    let data = json!({"project_id":project,"user_id":actor,"updates":updates});
    sqlx::query!(
        "INSERT INTO events(actor_id,project_id,action,target_type,target_id,data)
        VALUES($1,$2,'push','project',$2,$3)",
        actor,
        project,
        &data
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
        VALUES($1,'repository.push','project',$2,$3)",
        actor,
        project,
        &data
    )
    .execute(&mut *tx)
    .await?;
    // The server reacts to a push in process (pipelines, merge request refresh, webhooks,
    // search, mirrors); no worker consumes per-push jobs, so none are queued here.
    tx.commit().await
}

//! Project imports (REPO-7): the import queue, its status, and the batched writes of the
//! GitLab importer. Every imported entity is recorded in `import_entities` in the same
//! transaction that creates it, so a resumed import never creates it twice.
use serde_json::Value;
use sqlx::{PgConnection, PgPool, Result};

pub struct NewImport<'a> {
    pub source: &'a str,
    pub source_url: &'a str,
    pub source_project: Option<&'a str>,
}

/// Records an import for a project created in `tx`; `seal` seals the credentials for the
/// row id (`None`: no credentials).
pub async fn create(
    tx: &mut PgConnection,
    project: i64,
    actor: i64,
    i: &NewImport<'_>,
    seal: &(dyn Fn(i64) -> std::result::Result<Option<Vec<u8>>, ()> + Send + Sync),
) -> Result<i64> {
    let id = sqlx::query_scalar!(
        "INSERT INTO imports(project_id,source,source_url,source_project,created_by)
        VALUES($1,$2,$3,$4,$5) RETURNING id",
        project,
        i.source,
        i.source_url,
        i.source_project,
        actor
    )
    .fetch_one(&mut *tx)
    .await?;
    let sealed =
        seal(id).map_err(|()| sqlx::Error::Protocol("credentials could not be sealed".into()))?;
    sqlx::query!(
        "UPDATE imports SET credentials_enc=$2 WHERE id=$1",
        id,
        sealed
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
        VALUES($1,'project.import','project',$2,
        jsonb_build_object('source',$3::text,'url',$4::text,'source_project',$5::text))",
        actor,
        project,
        i.source,
        i.source_url,
        i.source_project
    )
    .execute(&mut *tx)
    .await?;
    Ok(id)
}

/// Imports of `user` that have not ended.
pub async fn running_for(pool: &PgPool, user: i64) -> Result<i64> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM imports WHERE created_by=$1 AND status IN ('scheduled','started')"#,
        user
    )
    .fetch_one(pool)
    .await
}

pub struct Status {
    pub id: i64,
    pub project_id: i64,
    pub source: String,
    pub source_url: String,
    pub source_project: Option<String>,
    pub status: String,
    pub stage: String,
    pub stats: Value,
    pub error: Option<String>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

pub async fn status(pool: &PgPool, project: i64) -> Result<Option<Status>> {
    sqlx::query_as!(
        Status,
        r#"SELECT id,project_id,source,source_url,source_project,status,stage,stats,error,
        registry_time(created_at) AS "created_at!",registry_time(started_at) AS started_at,
        registry_time(finished_at) AS finished_at
        FROM imports WHERE project_id=$1"#,
        project
    )
    .fetch_optional(pool)
    .await
}

pub struct Claimed {
    pub id: i64,
    pub run: i64,
    pub project_id: i64,
    pub source: String,
    pub source_url: String,
    pub source_project: Option<String>,
    pub credentials_enc: Option<Vec<u8>>,
    pub stage: String,
    pub stats: Value,
    pub attempts: i32,
    pub created_by: i64,
}

/// Claims one due import (with a lease) whose project has no mirror running.
pub async fn claim(pool: &PgPool, lease_seconds: i32) -> Result<Option<Claimed>> {
    sqlx::query_as!(
        Claimed,
        "UPDATE imports SET status='started',attempts=attempts+1,run=run+1,
        locked_until=now()+make_interval(secs=>$1),started_at=coalesce(started_at,now()),updated_at=now()
        WHERE id=(SELECT i.id FROM imports i
            WHERE i.status IN ('scheduled','started') AND i.run_at<=now()
              AND (i.locked_until IS NULL OR i.locked_until<now())
              AND NOT EXISTS (SELECT 1 FROM mirrors m WHERE m.project_id=i.project_id AND m.locked_until>now())
            ORDER BY i.run_at,i.id LIMIT 1 FOR UPDATE SKIP LOCKED)
        RETURNING id,run,project_id,source,source_url,source_project,credentials_enc,stage,stats,
        attempts,created_by",
        f64::from(lease_seconds)
    )
    .fetch_optional(pool)
    .await
}

/// Extends the lease of run `run` and stores progress. False when the claim was lost.
pub async fn progress(
    pool: &PgPool,
    id: i64,
    run: i64,
    stage: &str,
    stats: &Value,
    lease_seconds: i32,
) -> Result<bool> {
    Ok(sqlx::query!(
        "UPDATE imports SET stage=$3,stats=$4,locked_until=now()+make_interval(secs=>$5),updated_at=now()
        WHERE id=$1 AND run=$2 AND status='started'",
        id,
        run,
        stage,
        stats,
        f64::from(lease_seconds)
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// Ends run `run`: finished, failed for good (credentials removed), or retried later.
pub async fn finish(
    pool: &PgPool,
    id: i64,
    run: i64,
    outcome: Outcome<'_>,
    stats: &Value,
) -> Result<bool> {
    let (status, error, retry_seconds) = match outcome {
        Outcome::Finished => ("finished", None, 0.0),
        Outcome::Failed(e) => ("failed", Some(e), 0.0),
        Outcome::Retry(e, seconds) => ("started", Some(e), f64::from(seconds)),
    };
    Ok(sqlx::query!(
        "UPDATE imports SET status=$3,error=left($4,1024),stats=$5,locked_until=NULL,
        stage=CASE WHEN $3='finished' THEN 'done' ELSE stage END,
        credentials_enc=CASE WHEN $3='started' THEN credentials_enc END,
        finished_at=CASE WHEN $3='started' THEN NULL ELSE now() END,
        run_at=now()+make_interval(secs=>$6),updated_at=now()
        WHERE id=$1 AND run=$2 AND status='started'",
        id,
        run,
        status,
        error,
        stats,
        retry_seconds
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

#[derive(Clone, Copy)]
pub enum Outcome<'a> {
    Finished,
    Failed(&'a str),
    Retry(&'a str, i32),
}

/// The default branch of an imported (still empty) project.
pub async fn set_default_branch(pool: &PgPool, project: i64, branch: &str) -> Result<()> {
    sqlx::query!(
        "UPDATE projects SET default_branch=$2,updated_at=now() WHERE id=$1",
        project,
        branch
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Entities of `kind` this import already created, as (source id, BiGit id).
pub async fn mapped(pool: &PgPool, import: i64, kind: &str) -> Result<Vec<(i64, i64)>> {
    Ok(sqlx::query!(
        "SELECT source_id,target_id FROM import_entities WHERE import_id=$1 AND kind=$2",
        import,
        kind
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| (r.source_id, r.target_id))
    .collect())
}

pub async fn record(
    tx: &mut PgConnection,
    import: i64,
    kind: &str,
    source: i64,
    target: i64,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO import_entities(import_id,kind,source_id,target_id) VALUES($1,$2,$3,$4)",
        import,
        kind,
        source,
        target
    )
    .execute(tx)
    .await?;
    Ok(())
}

/// Whether an import by `user` may attribute content to other BiGit users: only an
/// active instance administrator's (GitLab's `MembersMapper` maps only for admins).
pub async fn maps_users(pool: &PgPool, user: i64) -> Result<bool> {
    Ok(sqlx::query_scalar!(
        r#"SELECT (is_admin AND state='active' AND NOT is_bot) AS "admin!" FROM users WHERE id=$1"#,
        user
    )
    .fetch_optional(pool)
    .await?
    .unwrap_or(false))
}

/// Active human users whose verified primary email is one of `emails`: (id, email).
/// Never by username and never by an unverified or secondary address.
pub async fn users(pool: &PgPool, emails: &[String]) -> Result<Vec<(i64, String)>> {
    Ok(sqlx::query!(
        r#"SELECT id,email::text AS "email!" FROM users
        WHERE state='active' AND NOT is_bot AND email_verified_at IS NOT NULL
          AND email=ANY($1::text[]::citext[])"#,
        emails
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| (r.id, r.email))
    .collect())
}

/// Which of `users` are members of the project with at least Reporter access (they can
/// see confidential issues), so they may be assigned.
pub async fn assignable(pool: &PgPool, project: i64, users: &[i64]) -> Result<Vec<i64>> {
    sqlx::query_scalar!(
        r#"SELECT u.id AS "id!" FROM users u, projects p
        WHERE p.id=$1 AND u.id=ANY($2::bigint[]) AND u.state='active'
          AND effective_level(u.id,p.namespace_id,p.id)>=20"#,
        project,
        users
    )
    .fetch_all(pool)
    .await
}

/// A project label (an existing one with the same title is reused).
pub async fn label(
    tx: &mut PgConnection,
    project: i64,
    title: &str,
    color: &str,
    description: &str,
) -> Result<i64> {
    sqlx::query_scalar!(
        r#"WITH new AS (INSERT INTO labels(project_id,title,color,description) VALUES($1,$2,$3,$4)
            ON CONFLICT DO NOTHING RETURNING id)
        SELECT id AS "id!" FROM new
        UNION ALL SELECT id FROM labels WHERE project_id=$1 AND title=$2 LIMIT 1"#,
        project,
        title,
        color,
        description
    )
    .fetch_one(tx)
    .await
}

pub struct NewMilestone<'a> {
    pub iid: i64,
    pub title: &'a str,
    pub description: &'a str,
    pub state: &'a str,
    pub start_date: Option<&'a str>,
    pub due_date: Option<&'a str>,
    pub created_at: &'a str,
    pub updated_at: &'a str,
}

/// A project milestone; `None` when the iid or title is taken.
pub async fn milestone(
    tx: &mut PgConnection,
    project: i64,
    m: &NewMilestone<'_>,
) -> Result<Option<i64>> {
    let id = sqlx::query_scalar!(
        "INSERT INTO milestones(project_id,iid,title,description,state,start_date,due_date,created_at,updated_at)
        VALUES($1,$2,$3,$4,$5,$6::text::date,$7::text::date,$8::text::timestamptz,$9::text::timestamptz)
        ON CONFLICT DO NOTHING RETURNING id",
        project,
        m.iid,
        m.title,
        m.description,
        m.state,
        m.start_date,
        m.due_date,
        m.created_at,
        m.updated_at
    )
    .fetch_optional(&mut *tx)
    .await?;
    if id.is_some() {
        sqlx::query!(
            "INSERT INTO internal_ids AS i(usage,project_id,group_id,last_value) VALUES('milestones',$1,NULL,$2)
            ON CONFLICT (usage,project_id,group_id) DO UPDATE SET last_value=greatest(i.last_value,excluded.last_value)",
            project,
            m.iid
        )
        .execute(&mut *tx)
        .await?;
    }
    Ok(id)
}

pub struct NewIssue<'a> {
    pub iid: i64,
    pub title: &'a str,
    pub description: &'a str,
    pub author_id: i64,
    pub closed: bool,
    pub confidential: bool,
    pub milestone_id: Option<i64>,
    pub due_date: Option<&'a str>,
    pub closed_at: Option<&'a str>,
    pub created_at: &'a str,
    pub updated_at: &'a str,
    pub assignees: &'a [i64],
    pub labels: &'a [i64],
}

/// An issue with its original number (the project's counter is raised past it);
/// `None` when the number is taken.
pub async fn issue(tx: &mut PgConnection, project: i64, i: &NewIssue<'_>) -> Result<Option<i64>> {
    let Some(id) = sqlx::query_scalar!(
        "INSERT INTO issues(project_id,iid,title,description_md,author_id,state,confidential,milestone_id,
            due_date,closed_at,created_at,updated_at)
        VALUES($1,$2,$3,$4,$5,CASE WHEN $6 THEN 'closed' ELSE 'opened' END,$7,$8,$9::text::date,
            CASE WHEN $6 THEN coalesce($10::text::timestamptz,$12::text::timestamptz) END,
            $11::text::timestamptz,$12::text::timestamptz)
        ON CONFLICT (project_id,iid) DO NOTHING RETURNING id",
        project,
        i.iid,
        i.title,
        i.description,
        i.author_id,
        i.closed,
        i.confidential,
        i.milestone_id,
        i.due_date,
        i.closed_at,
        i.created_at,
        i.updated_at
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    sqlx::query!(
        "INSERT INTO internal_ids AS n(usage,project_id,group_id,last_value) VALUES('issues',$1,NULL,$2)
        ON CONFLICT (usage,project_id,group_id) DO UPDATE SET last_value=greatest(n.last_value,excluded.last_value)",
        project,
        i.iid
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO issue_assignees(issue_id,user_id) SELECT $1,unnest($2::bigint[]) ON CONFLICT DO NOTHING",
        id,
        i.assignees
    )
    .execute(&mut *tx)
    .await?;
    links(tx, "issue", id, i.labels).await?;
    Ok(Some(id))
}

async fn links(tx: &mut PgConnection, kind: &str, id: i64, labels: &[i64]) -> Result<()> {
    sqlx::query!(
        "INSERT INTO labels_links(label_id,target_type,target_id) SELECT unnest($3::bigint[]),$1,$2
        ON CONFLICT DO NOTHING",
        kind,
        id,
        labels
    )
    .execute(tx)
    .await?;
    Ok(())
}

pub struct NewMergeRequest<'a> {
    pub iid: i64,
    pub title: &'a str,
    pub description: &'a str,
    pub author_id: i64,
    pub source_branch: &'a str,
    pub target_branch: &'a str,
    /// `opened`, `closed` or `merged`.
    pub state: &'a str,
    pub draft: bool,
    pub head_sha: &'a str,
    pub base_sha: &'a str,
    pub start_sha: &'a str,
    pub commits_count: i32,
    pub merge_commit_sha: Option<&'a str>,
    pub milestone_id: Option<i64>,
    pub merged_at: Option<&'a str>,
    pub closed_at: Option<&'a str>,
    pub created_at: &'a str,
    pub updated_at: &'a str,
    pub assignees: &'a [i64],
    pub labels: &'a [i64],
}

/// A merge request with its original number and one diff version; `None` when the
/// number is taken or an open merge request already uses the same branches.
pub async fn merge_request(
    tx: &mut PgConnection,
    project: i64,
    m: &NewMergeRequest<'_>,
) -> Result<Option<i64>> {
    let Some(id) = sqlx::query_scalar!(
        "INSERT INTO merge_requests(project_id,iid,title,description_md,author_id,source_project_id,
            source_branch,target_branch,state,draft,head_sha,base_sha,merge_commit_sha,milestone_id,
            merged_at,closed_at,created_at,updated_at)
        VALUES($1,$2,$3,$4,$5,$1,$6,$7,$8,$9,$10,$11,$12,$13,
            CASE WHEN $8='merged' THEN coalesce($14::text::timestamptz,$17::text::timestamptz) END,
            CASE WHEN $8='closed' THEN coalesce($15::text::timestamptz,$17::text::timestamptz) END,
            $16::text::timestamptz,$17::text::timestamptz)
        ON CONFLICT DO NOTHING RETURNING id",
        project,
        m.iid,
        m.title,
        m.description,
        m.author_id,
        m.source_branch,
        m.target_branch,
        m.state,
        m.draft,
        m.head_sha,
        m.base_sha,
        m.merge_commit_sha,
        m.milestone_id,
        m.merged_at,
        m.closed_at,
        m.created_at,
        m.updated_at
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    sqlx::query!(
        "INSERT INTO mr_versions(mr_id,head_sha,base_sha,start_sha,commits_count,created_at)
        VALUES($1,$2,$3,$4,$5,$6::text::timestamptz)",
        id,
        m.head_sha,
        m.base_sha,
        m.start_sha,
        m.commits_count,
        m.updated_at
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO internal_ids AS n(usage,project_id,group_id,last_value) VALUES('merge_requests',$1,NULL,$2)
        ON CONFLICT (usage,project_id,group_id) DO UPDATE SET last_value=greatest(n.last_value,excluded.last_value)",
        project,
        m.iid
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO mr_assignees(mr_id,user_id) SELECT $1,unnest($2::bigint[]) ON CONFLICT DO NOTHING",
        id,
        m.assignees
    )
    .execute(&mut *tx)
    .await?;
    links(tx, "mr", id, m.labels).await?;
    Ok(Some(id))
}

pub struct NewNote<'a> {
    pub author_id: i64,
    pub body: &'a str,
    pub created_at: &'a str,
    pub updated_at: &'a str,
}

/// A discussion with its notes, in order.
pub async fn discussion(
    tx: &mut PgConnection,
    project: i64,
    noteable_type: &str,
    noteable_id: i64,
    individual: bool,
    notes: &[NewNote<'_>],
) -> Result<()> {
    let Some(first) = notes.first() else {
        return Ok(());
    };
    let discussion = sqlx::query_scalar!(
        "INSERT INTO discussions(project_id,noteable_type,noteable_id,individual_note,created_at,updated_at)
        VALUES($1,$2,$3,$4,$5::text::timestamptz,$5::text::timestamptz) RETURNING id",
        project,
        noteable_type,
        noteable_id,
        individual,
        first.created_at
    )
    .fetch_one(&mut *tx)
    .await?;
    let authors: Vec<i64> = notes.iter().map(|n| n.author_id).collect();
    let bodies: Vec<&str> = notes.iter().map(|n| n.body).collect();
    let created: Vec<&str> = notes.iter().map(|n| n.created_at).collect();
    let updated: Vec<&str> = notes.iter().map(|n| n.updated_at).collect();
    sqlx::query!(
        "INSERT INTO notes(discussion_id,author_id,body_md,created_at,updated_at)
        SELECT $1,a,b,c::timestamptz,u::timestamptz
        FROM unnest($2::bigint[],$3::text[],$4::text[],$5::text[]) WITH ORDINALITY AS t(a,b,c,u,n)
        ORDER BY n",
        discussion,
        &authors,
        &bodies as &[&str],
        &created as &[&str],
        &updated as &[&str]
    )
    .execute(tx)
    .await?;
    Ok(())
}

/// The project's labels, as (id, title).
pub async fn project_labels(pool: &PgPool, project: i64) -> Result<Vec<(i64, String)>> {
    Ok(sqlx::query!(
        "SELECT id,title FROM labels WHERE project_id=$1 ORDER BY id LIMIT 5000",
        project
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| (r.id, r.title))
    .collect())
}

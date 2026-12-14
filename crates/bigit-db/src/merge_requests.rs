//! Merge requests: project scope with merge settings, keyset-paginated filtered lists,
//! versions, assignees and reviewers, approvals, the cached conflict check, the merge lock,
//! closing issues, viewed files and diff positions. Page loads are set-based (`= ANY`).
use serde_json::Value;
use sqlx::{PgConnection, PgPool, Result};

/// The project a merge request endpoint addresses, with its merge settings and the
/// viewer's effective access level.
pub struct Project {
    pub id: i64,
    pub namespace_id: i64,
    pub full_path: String,
    pub visibility: String,
    pub archived: bool,
    pub mrs_enabled: bool,
    pub default_branch: String,
    pub merge_method: String,
    pub squash_option: String,
    pub reset_approvals_on_push: bool,
    pub only_merge_if_threads_resolved: bool,
    pub remove_source_branch_default: bool,
    pub level: i16,
}

pub async fn scope(
    pool: &PgPool,
    viewer: i64,
    id: Option<i64>,
    path: Option<&str>,
) -> Result<Option<Project>> {
    sqlx::query_as!(
        Project,
        r#"SELECT id,namespace_id,full_path::text AS "full_path!",visibility,
        (archived_at IS NOT NULL) AS "archived!",mrs_enabled,default_branch,merge_method,squash_option,
        reset_approvals_on_push,only_merge_if_threads_resolved,remove_source_branch_default,
        effective_level($1,namespace_id,id) AS "level!"
        FROM projects WHERE deleted_at IS NULL AND (id=$2 OR full_path=$3::text::citext)"#,
        viewer,
        id,
        path
    )
    .fetch_optional(pool)
    .await
}

/// Settings of a project by id (post-receive bookkeeping has no viewer).
pub async fn settings(pool: &PgPool, id: i64) -> Result<Option<Project>> {
    sqlx::query_as!(
        Project,
        r#"SELECT id,namespace_id,full_path::text AS "full_path!",visibility,
        (archived_at IS NOT NULL) AS "archived!",mrs_enabled,default_branch,merge_method,squash_option,
        reset_approvals_on_push,only_merge_if_threads_resolved,remove_source_branch_default,
        0::smallint AS "level!"
        FROM projects WHERE deleted_at IS NULL AND id=$1"#,
        id
    )
    .fetch_optional(pool)
    .await
}

pub struct MergeRequest {
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
    pub title: String,
    pub description: String,
    pub author_id: i64,
    pub source_project_id: i64,
    pub source_branch: String,
    pub target_branch: String,
    pub state: String,
    pub draft: bool,
    pub merge_status: String,
    pub merge_status_target_sha: Option<String>,
    pub merge_status_head_sha: Option<String>,
    pub conflict_paths: Vec<String>,
    pub fast_forward: bool,
    pub head_sha: String,
    pub base_sha: String,
    pub merge_commit_sha: Option<String>,
    pub squash: bool,
    pub remove_source_branch: bool,
    pub merge_user_id: Option<i64>,
    pub merged_at: Option<String>,
    pub closed_at: Option<String>,
    pub closed_by_id: Option<i64>,
    pub milestone_id: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
    /// Microseconds since the epoch of `updated_at`, for keyset cursors.
    pub updated_key: i64,
}

// The column list shared by every read (SQL stays a literal).
macro_rules! select {
    ([$($tail:tt)+] $(, $arg:expr)*) => {
        sqlx::query_as!(
            MergeRequest,
            r#"SELECT m.id,m.iid,m.project_id,m.title,m.description_md AS description,m.author_id,
            m.source_project_id,m.source_branch,m.target_branch,m.state,m.draft,m.merge_status,
            m.merge_status_target_sha,m.merge_status_head_sha,m.conflict_paths,m.fast_forward,
            m.head_sha,m.base_sha,m.merge_commit_sha,m.squash,m.remove_source_branch,m.merge_user_id,
            to_char(m.merged_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS merged_at,
            to_char(m.closed_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS closed_at,
            m.closed_by_id,m.milestone_id,
            to_char(m.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
            to_char(m.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
            (extract(epoch FROM m.updated_at)*1000000)::bigint AS "updated_key!"
            FROM merge_requests m "# + $($tail)+
            $(, $arg)*
        )
    };
}

pub use crate::issues::{After, Order, Presence};

/// "Merge when pipeline succeeds" state of a page of merge requests.
pub struct AutoMerge {
    pub mr_id: i64,
    pub enabled: bool,
}

pub async fn auto_merge(pool: &PgPool, ids: &[i64]) -> Result<Vec<AutoMerge>> {
    sqlx::query_as!(
        AutoMerge,
        "SELECT id AS mr_id,merge_when_pipeline_succeeds AS enabled FROM merge_requests WHERE id=ANY($1)",
        ids
    )
    .fetch_all(pool)
    .await
}

/// The head pipeline of each merge request: the newest non-AI pipeline for its head commit,
/// run for the merge request or its source branch. Merge requests without one are absent.
pub struct HeadPipeline {
    pub mr_id: i64,
    pub id: i64,
    pub iid: i64,
    pub status: String,
    pub ref_name: String,
    pub sha: String,
}

pub async fn head_pipelines(pool: &PgPool, ids: &[i64]) -> Result<Vec<HeadPipeline>> {
    sqlx::query_as!(
        HeadPipeline,
        r#"SELECT m.id AS mr_id,p.id,p.iid,p.status,p.ref AS ref_name,p.sha
        FROM merge_requests m CROSS JOIN LATERAL (
            SELECT c.id,c.iid,c.status,c.ref,c.sha FROM ci_pipelines c
            WHERE c.project_id=m.project_id AND c.sha=m.head_sha AND c.source<>'ai'
              AND (c.ref=m.source_branch OR c.mr_id=m.id)
            ORDER BY c.id DESC LIMIT 1) p
        WHERE m.id=ANY($1)"#,
        ids
    )
    .fetch_all(pool)
    .await
}

/// Filters for merge request lists.
pub struct Filter<'a> {
    pub project_id: i64,
    pub namespace_id: i64,
    /// `opened` (includes `locked`), `closed`, `merged`, or `None` for all.
    pub state: Option<&'a str>,
    pub author_id: Option<i64>,
    pub assignee: Presence,
    pub assignee_id: Option<i64>,
    pub reviewer: Presence,
    pub reviewer_id: Option<i64>,
    pub labels: &'a [String],
    pub label_presence: Presence,
    pub milestone: Presence,
    pub milestone_title: Option<&'a str>,
    pub draft: Option<bool>,
    pub source_branch: Option<&'a str>,
    pub target_branch: Option<&'a str>,
    /// A complete ILIKE pattern with wildcards escaped.
    pub search: Option<&'a str>,
}

// The filter text is shared by the list (`select`) and the tab counts (`counted`).
macro_rules! filtered {
    ($mac:ident, $tail:literal, $f:expr $(, $arg:expr)*) => {
        $mac!(
            ["WHERE m.project_id=$1
            AND ($2::text IS NULL OR m.state=$2 OR ($2='opened' AND m.state='locked'))
            AND ($3::bigint IS NULL OR m.author_id=$3)
            AND ($4::text IS NULL OR ($4='none') <> EXISTS(SELECT 1 FROM mr_assignees a WHERE a.mr_id=m.id))
            AND ($5::bigint IS NULL OR EXISTS(SELECT 1 FROM mr_assignees a WHERE a.mr_id=m.id AND a.user_id=$5))
            AND ($6::text IS NULL OR ($6='none') <> EXISTS(SELECT 1 FROM mr_reviewers r WHERE r.mr_id=m.id))
            AND ($7::bigint IS NULL OR EXISTS(SELECT 1 FROM mr_reviewers r WHERE r.mr_id=m.id AND r.user_id=$7))
            AND (cardinality($8::text[])=0 OR m.id IN (SELECT ll.target_id FROM labels l
                 JOIN labels_links ll ON ll.label_id=l.id AND ll.target_type='mr'
                 WHERE l.title=ANY($8)
                   AND (l.project_id=$1 OR l.group_id=ANY((SELECT ancestor_group_ids($14))::bigint[]))
                 GROUP BY ll.target_id HAVING count(DISTINCT l.title)=cardinality($8::text[])))
            AND ($9::text IS NULL OR ($9='none') <> EXISTS(SELECT 1 FROM labels_links ll
                 WHERE ll.target_type='mr' AND ll.target_id=m.id))
            AND ($10::text IS NULL OR ($10='none')=(m.milestone_id IS NULL))
            AND ($11::text IS NULL OR m.milestone_id IN (SELECT ms.id FROM milestones ms WHERE ms.title=$11
                 AND (ms.project_id=$1 OR ms.group_id=ANY((SELECT ancestor_group_ids($14))::bigint[]))))
            AND ($12::bool IS NULL OR m.draft=$12)
            AND ($13::text IS NULL OR m.source_branch=$13)
            AND ($15::text IS NULL OR m.target_branch=$15)
            AND ($16::text IS NULL OR m.title ILIKE $16 OR m.description_md ILIKE $16) " + $tail],
            $f.project_id,
            $f.state,
            $f.author_id,
            $f.assignee.param(),
            $f.assignee_id,
            $f.reviewer.param(),
            $f.reviewer_id,
            $f.labels,
            $f.label_presence.param(),
            $f.milestone.param(),
            $f.milestone_title,
            $f.draft,
            $f.source_branch,
            $f.namespace_id,
            $f.target_branch,
            $f.search
            $(, $arg)*
        )
    };
}

pub async fn list(
    pool: &PgPool,
    f: &Filter<'_>,
    order: Order,
    after: Option<After>,
    limit: i64,
) -> Result<Vec<MergeRequest>> {
    let (key, id) = after.map_or((None, None), |a| (Some(a.key), Some(a.id)));
    match order {
        Order::CreatedDesc => {
            filtered!(
                select,
                "AND ($17::bigint IS NULL OR m.iid<$17) ORDER BY m.iid DESC LIMIT $18",
                f,
                key,
                limit
            )
            .fetch_all(pool)
            .await
        }
        Order::CreatedAsc => {
            filtered!(
                select,
                "AND ($17::bigint IS NULL OR m.iid>$17) ORDER BY m.iid ASC LIMIT $18",
                f,
                key,
                limit
            )
            .fetch_all(pool)
            .await
        }
        Order::UpdatedDesc => {
            filtered!(
                select,
                "AND ($17::bigint IS NULL OR (m.updated_at,m.id)<('epoch'::timestamptz+$17*interval '1 microsecond',$18))
                ORDER BY m.updated_at DESC,m.id DESC LIMIT $19",
                f,
                key,
                id,
                limit
            )
            .fetch_all(pool)
            .await
        }
        Order::UpdatedAsc => {
            filtered!(
                select,
                "AND ($17::bigint IS NULL OR (m.updated_at,m.id)>('epoch'::timestamptz+$17*interval '1 microsecond',$18))
                ORDER BY m.updated_at ASC,m.id ASC LIMIT $19",
                f,
                key,
                id,
                limit
            )
            .fetch_all(pool)
            .await
        }
    }
}

pub struct Statistics {
    pub opened: i64,
    pub merged: i64,
    pub closed: i64,
}

macro_rules! counted {
    ([$($tail:tt)+] $(, $arg:expr)*) => {
        sqlx::query_as!(
            Statistics,
            r#"SELECT count(*) FILTER (WHERE m.state IN ('opened','locked')) AS "opened!",
            count(*) FILTER (WHERE m.state='merged') AS "merged!",
            count(*) FILTER (WHERE m.state='closed') AS "closed!"
            FROM merge_requests m "# + $($tail)+
            $(, $arg)*
        )
    };
}

/// Counts for the list tabs under the same filters (the state filter is ignored).
pub async fn statistics(pool: &PgPool, f: &Filter<'_>) -> Result<Statistics> {
    let f = Filter { state: None, ..*f };
    filtered!(counted, "", f).fetch_one(pool).await
}

pub async fn get(pool: &PgPool, project_id: i64, iid: i64) -> Result<Option<MergeRequest>> {
    select!(["WHERE m.project_id=$1 AND m.iid=$2"], project_id, iid)
        .fetch_optional(pool)
        .await
}

/// Lock a merge request row for an update in the caller's transaction.
pub async fn lock(
    db: &mut PgConnection,
    project_id: i64,
    iid: i64,
) -> Result<Option<MergeRequest>> {
    select!(
        ["WHERE m.project_id=$1 AND m.iid=$2 FOR UPDATE OF m"],
        project_id,
        iid
    )
    .fetch_optional(db)
    .await
}

/// Open merge requests whose source branch is one of `branches` (push bookkeeping).
pub async fn open_by_source(
    pool: &PgPool,
    project_id: i64,
    branches: &[String],
    limit: i64,
) -> Result<Vec<MergeRequest>> {
    select!(["WHERE m.source_project_id=$1 AND m.source_branch=ANY($2) AND m.state IN ('opened','locked')
        ORDER BY m.id LIMIT $3"],
        project_id,
        branches,
        limit
    )
    .fetch_all(pool)
    .await
}

/// Open merge requests whose target branch is one of `branches`.
pub async fn open_by_target(
    pool: &PgPool,
    project_id: i64,
    branches: &[String],
    limit: i64,
) -> Result<Vec<MergeRequest>> {
    select!(
        [
            "WHERE m.project_id=$1 AND m.target_branch=ANY($2) AND m.state IN ('opened','locked')
        ORDER BY m.id LIMIT $3"
        ],
        project_id,
        branches,
        limit
    )
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------------------
// People.

pub struct Member {
    pub mr_id: i64,
    pub user_id: i64,
}

pub async fn assignees(pool: &PgPool, mrs: &[i64]) -> Result<Vec<Member>> {
    sqlx::query_as!(
        Member,
        "SELECT mr_id,user_id FROM mr_assignees WHERE mr_id=ANY($1) ORDER BY mr_id,created_at,user_id",
        mrs
    )
    .fetch_all(pool)
    .await
}

pub struct Reviewer {
    pub mr_id: i64,
    pub user_id: i64,
    pub state: String,
}

pub async fn reviewers(pool: &PgPool, mrs: &[i64]) -> Result<Vec<Reviewer>> {
    sqlx::query_as!(
        Reviewer,
        "SELECT mr_id,user_id,state FROM mr_reviewers WHERE mr_id=ANY($1) ORDER BY mr_id,created_at,user_id",
        mrs
    )
    .fetch_all(pool)
    .await
}

pub use crate::issues::Named;

pub async fn current_assignees(db: &mut PgConnection, mr: i64) -> Result<Vec<Named>> {
    sqlx::query_as!(
        Named,
        r#"SELECT u.id,u.username::text AS "name!" FROM mr_assignees a JOIN users u ON u.id=a.user_id
        WHERE a.mr_id=$1 ORDER BY a.created_at,u.id"#,
        mr
    )
    .fetch_all(db)
    .await
}

pub async fn current_reviewers(db: &mut PgConnection, mr: i64) -> Result<Vec<Named>> {
    sqlx::query_as!(
        Named,
        r#"SELECT u.id,u.username::text AS "name!" FROM mr_reviewers r JOIN users u ON u.id=r.user_id
        WHERE r.mr_id=$1 ORDER BY r.created_at,u.id"#,
        mr
    )
    .fetch_all(db)
    .await
}

/// Users who may be assigned or asked to review: active humans with Reporter+ access
/// (they must be able to read the merge request).
pub async fn eligible(
    db: &mut PgConnection,
    project_id: i64,
    namespace_id: i64,
    ids: &[i64],
) -> Result<Vec<Named>> {
    sqlx::query_as!(
        Named,
        r#"SELECT id,username::text AS "name!" FROM users
        WHERE id=ANY($3) AND state='active' AND NOT is_bot AND effective_level(id,$2,$1)>=20"#,
        project_id,
        namespace_id,
        ids
    )
    .fetch_all(db)
    .await
}

pub async fn set_assignees(db: &mut PgConnection, mr: i64, ids: &[i64]) -> Result<()> {
    sqlx::query!(
        "DELETE FROM mr_assignees WHERE mr_id=$1 AND user_id<>ALL($2)",
        mr,
        ids
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "INSERT INTO mr_assignees(mr_id,user_id)
        SELECT $1,u FROM unnest($2::bigint[]) WITH ORDINALITY AS t(u,n) ORDER BY n ON CONFLICT DO NOTHING",
        mr,
        ids
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn set_reviewers(db: &mut PgConnection, mr: i64, ids: &[i64]) -> Result<()> {
    sqlx::query!(
        "DELETE FROM mr_reviewers WHERE mr_id=$1 AND user_id<>ALL($2)",
        mr,
        ids
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "INSERT INTO mr_reviewers(mr_id,user_id)
        SELECT $1,u FROM unnest($2::bigint[]) WITH ORDINALITY AS t(u,n) ORDER BY n ON CONFLICT DO NOTHING",
        mr,
        ids
    )
    .execute(db)
    .await?;
    Ok(())
}

/// A reviewer's own review state after approving or commenting.
pub async fn reviewed(db: &mut PgConnection, mr: i64, user: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE mr_reviewers SET state='reviewed' WHERE mr_id=$1 AND user_id=$2",
        mr,
        user
    )
    .execute(db)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Writes.

pub struct NewMergeRequest<'a> {
    pub project_id: i64,
    pub author_id: i64,
    pub title: &'a str,
    pub description: &'a str,
    pub source_branch: &'a str,
    pub target_branch: &'a str,
    pub draft: bool,
    pub head_sha: &'a str,
    pub base_sha: &'a str,
    pub squash: bool,
    pub remove_source_branch: bool,
    pub milestone_id: Option<i64>,
}

/// Insert with the next project iid. `None` when another open merge request already
/// uses the same source and target branch.
pub async fn insert(db: &mut PgConnection, m: &NewMergeRequest<'_>) -> Result<Option<(i64, i64)>> {
    let row = sqlx::query!(
        "INSERT INTO merge_requests(project_id,iid,title,description_md,author_id,source_project_id,
            source_branch,target_branch,draft,head_sha,base_sha,squash,remove_source_branch,milestone_id)
        VALUES($1,next_iid('merge_requests',$1,NULL),$2,$3,$4,$1,$5,$6,$7,$8,$9,$10,$11,$12)
        ON CONFLICT (project_id,source_project_id,source_branch,target_branch) WHERE state IN ('opened','locked')
        DO NOTHING RETURNING id,iid",
        m.project_id,
        m.title,
        m.description,
        m.author_id,
        m.source_branch,
        m.target_branch,
        m.draft,
        m.head_sha,
        m.base_sha,
        m.squash,
        m.remove_source_branch,
        m.milestone_id
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(|r| (r.id, r.iid)))
}

pub struct Fields<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub draft: bool,
    pub target_branch: &'a str,
    pub milestone_id: Option<i64>,
    pub squash: bool,
    pub remove_source_branch: bool,
}

/// Write the final field values; a new target branch invalidates the conflict check.
/// Fails with a unique violation when the new target collides with another open request.
pub async fn write(db: &mut PgConnection, id: i64, f: &Fields<'_>) -> Result<()> {
    sqlx::query!(
        "UPDATE merge_requests SET title=$2,description_md=$3,draft=$4,
        merge_status=CASE WHEN target_branch=$5 THEN merge_status ELSE 'unchecked' END,
        target_branch=$5,milestone_id=$6,squash=$7,remove_source_branch=$8,updated_at=now()
        WHERE id=$1",
        id,
        f.title,
        f.description,
        f.draft,
        f.target_branch,
        f.milestone_id,
        f.squash,
        f.remove_source_branch
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Close (`closed = true`, from `opened`) or reopen (from `closed`). Returns false when
/// the merge request is not in the required state. Reopening fails with a unique
/// violation when another open request uses the same branches.
pub async fn set_closed(db: &mut PgConnection, id: i64, actor: i64, closed: bool) -> Result<bool> {
    Ok(sqlx::query!(
        "UPDATE merge_requests SET
        state=CASE WHEN $3 THEN 'closed' ELSE 'opened' END,
        closed_at=CASE WHEN $3 THEN now() END,closed_by_id=CASE WHEN $3 THEN $2::bigint END,
        merge_status='unchecked',updated_at=now()
        WHERE id=$1 AND state=CASE WHEN $3 THEN 'opened' ELSE 'closed' END",
        id,
        actor,
        closed
    )
    .execute(db)
    .await?
    .rows_affected()
        == 1)
}

pub async fn touch(db: &mut PgConnection, id: i64) -> Result<()> {
    sqlx::query!("UPDATE merge_requests SET updated_at=now() WHERE id=$1", id)
        .execute(db)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Versions.

pub struct Version {
    pub id: i64,
    pub mr_id: i64,
    pub head_sha: String,
    pub base_sha: String,
    pub start_sha: String,
    pub commits_count: i32,
    pub created_at: String,
}

pub async fn add_version(
    db: &mut PgConnection,
    mr: i64,
    head: &str,
    base: &str,
    start: &str,
    commits: i32,
) -> Result<i64> {
    sqlx::query_scalar!(
        "INSERT INTO mr_versions(mr_id,head_sha,base_sha,start_sha,commits_count) VALUES($1,$2,$3,$4,$5) RETURNING id",
        mr,
        head,
        base,
        start,
        commits
    )
    .fetch_one(db)
    .await
}

/// Newest first.
pub async fn versions(pool: &PgPool, mr: i64) -> Result<Vec<Version>> {
    sqlx::query_as!(
        Version,
        r#"SELECT id,mr_id,head_sha,base_sha,start_sha,commits_count,
        to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
        FROM mr_versions WHERE mr_id=$1 ORDER BY id DESC LIMIT 1000"#,
        mr
    )
    .fetch_all(pool)
    .await
}

/// One version, or the latest with `id = None`.
pub async fn version(pool: &PgPool, mr: i64, id: Option<i64>) -> Result<Option<Version>> {
    sqlx::query_as!(
        Version,
        r#"SELECT id,mr_id,head_sha,base_sha,start_sha,commits_count,
        to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
        FROM mr_versions WHERE mr_id=$1 AND ($2::bigint IS NULL OR id=$2) ORDER BY id DESC LIMIT 1"#,
        mr,
        id
    )
    .fetch_optional(pool)
    .await
}

/// The latest version of each merge request.
pub async fn latest_versions(pool: &PgPool, mrs: &[i64]) -> Result<Vec<Version>> {
    sqlx::query_as!(
        Version,
        r#"SELECT DISTINCT ON (mr_id) id,mr_id,head_sha,base_sha,start_sha,commits_count,
        to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
        FROM mr_versions WHERE mr_id=ANY($1) ORDER BY mr_id,id DESC"#,
        mrs
    )
    .fetch_all(pool)
    .await
}

/// Record a new source head and merge base after a push; invalidates the conflict check.
pub async fn set_head(db: &mut PgConnection, mr: i64, head: &str, base: &str) -> Result<()> {
    sqlx::query!(
        "UPDATE merge_requests SET head_sha=$2,base_sha=$3,merge_status='unchecked',updated_at=now() WHERE id=$1",
        mr,
        head,
        base
    )
    .execute(db)
    .await?;
    Ok(())
}

/// The target moved: the cached conflict check no longer applies.
pub async fn invalidate(pool: &PgPool, ids: &[i64]) -> Result<()> {
    sqlx::query!(
        "UPDATE merge_requests SET merge_status='unchecked' WHERE id=ANY($1) AND merge_status<>'unchecked'",
        ids
    )
    .execute(pool)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Conflict check cache.

pub struct Status<'a> {
    pub target_sha: &'a str,
    pub head_sha: &'a str,
    pub can_be_merged: bool,
    pub conflicts: &'a [String],
    pub fast_forward: bool,
}

/// Store the result of a conflict check unless the merge request moved meanwhile.
pub async fn cache_status(pool: &PgPool, mr: i64, s: &Status<'_>) -> Result<()> {
    sqlx::query!(
        "UPDATE merge_requests SET
        merge_status=CASE WHEN $4 THEN 'can_be_merged' ELSE 'cannot_be_merged' END,
        merge_status_target_sha=$2,merge_status_head_sha=$3,conflict_paths=$5,fast_forward=$6
        WHERE id=$1 AND head_sha=$3",
        mr,
        s.target_sha,
        s.head_sha,
        s.can_be_merged,
        s.conflicts,
        s.fast_forward
    )
    .execute(pool)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Approvals.

pub struct Approval {
    pub mr_id: i64,
    pub user_id: i64,
    pub head_sha: String,
    pub created_at: String,
}

pub async fn approvals(pool: &PgPool, mrs: &[i64]) -> Result<Vec<Approval>> {
    sqlx::query_as!(
        Approval,
        r#"SELECT mr_id,user_id,head_sha,
        to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
        FROM mr_approvals WHERE mr_id=ANY($1) ORDER BY mr_id,created_at,user_id"#,
        mrs
    )
    .fetch_all(pool)
    .await
}

/// Approvals that still count: from users who can still approve (active, Developer+,
/// not the author).
pub async fn valid_approvals(
    pool: &PgPool,
    mr: i64,
    project_id: i64,
    namespace_id: i64,
) -> Result<i64> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM mr_approvals a JOIN users u ON u.id=a.user_id
        JOIN merge_requests m ON m.id=a.mr_id
        WHERE a.mr_id=$1 AND u.state='active' AND a.user_id<>m.author_id
        AND effective_level(u.id,$3,$2)>=30"#,
        mr,
        project_id,
        namespace_id
    )
    .fetch_one(pool)
    .await
}

/// Returns false when the user had already approved.
pub async fn approve(db: &mut PgConnection, mr: i64, user: i64, head: &str) -> Result<bool> {
    Ok(sqlx::query!(
        "INSERT INTO mr_approvals(mr_id,user_id,head_sha) VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
        mr,
        user,
        head
    )
    .execute(db)
    .await?
    .rows_affected()
        == 1)
}

pub async fn unapprove(db: &mut PgConnection, mr: i64, user: i64) -> Result<bool> {
    Ok(sqlx::query!(
        "DELETE FROM mr_approvals WHERE mr_id=$1 AND user_id=$2",
        mr,
        user
    )
    .execute(db)
    .await?
    .rows_affected()
        == 1)
}

pub async fn reset_approvals(db: &mut PgConnection, mr: i64) -> Result<u64> {
    Ok(sqlx::query!("DELETE FROM mr_approvals WHERE mr_id=$1", mr)
        .execute(db)
        .await?
        .rows_affected())
}

// ---------------------------------------------------------------------------------------
// Threads.

/// Resolvable threads not yet resolved.
pub async fn unresolved_threads(pool: &PgPool, mr: i64) -> Result<i64> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM discussions
        WHERE noteable_type='mr' AND noteable_id=$1 AND resolvable AND resolved_at IS NULL"#,
        mr
    )
    .fetch_one(pool)
    .await
}

pub struct Thread {
    pub mr_id: i64,
    pub resolvable: i64,
    pub resolved: i64,
}

pub async fn thread_counts(pool: &PgPool, mrs: &[i64]) -> Result<Vec<Thread>> {
    sqlx::query_as!(
        Thread,
        r#"SELECT noteable_id AS mr_id,count(*) FILTER (WHERE resolvable) AS "resolvable!",
        count(*) FILTER (WHERE resolved_at IS NOT NULL) AS "resolved!"
        FROM discussions WHERE noteable_type='mr' AND noteable_id=ANY($1) GROUP BY noteable_id"#,
        mrs
    )
    .fetch_all(pool)
    .await
}

/// A diff discussion: its first note's position.
pub struct Positioned {
    pub discussion_id: i64,
    pub note_id: i64,
    pub position: Value,
}

/// Current (not outdated) diff discussions, oldest first, at most `limit`.
pub async fn positioned(pool: &PgPool, mr: i64, limit: i64) -> Result<Vec<Positioned>> {
    sqlx::query_as!(
        Positioned,
        r#"SELECT d.id AS discussion_id,n.id AS note_id,n.position AS "position!"
        FROM discussions d CROSS JOIN LATERAL (
            SELECT id,position FROM notes WHERE discussion_id=d.id ORDER BY id LIMIT 1) n
        WHERE d.noteable_type='mr' AND d.noteable_id=$1 AND NOT d.outdated AND n.position IS NOT NULL
        ORDER BY d.id LIMIT $2"#,
        mr,
        limit
    )
    .fetch_all(pool)
    .await
}

/// Set the position of a new diff note (its original and current position).
pub async fn place(db: &mut PgConnection, note: i64, position: &Value) -> Result<()> {
    sqlx::query!(
        "UPDATE notes SET position=$2,original_position=$2 WHERE id=$1",
        note,
        position
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Move diff notes to traced positions and mark others outdated, in one statement each.
pub async fn retrace(
    db: &mut PgConnection,
    moved_notes: &[i64],
    moved_positions: &[Value],
    outdated_discussions: &[i64],
) -> Result<()> {
    sqlx::query!(
        "UPDATE notes n SET position=t.position FROM unnest($1::bigint[],$2::jsonb[]) AS t(id,position)
        WHERE n.id=t.id",
        moved_notes,
        moved_positions
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "UPDATE discussions SET outdated=true,updated_at=now() WHERE id=ANY($1)",
        outdated_discussions
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Suggestion notes being applied: user notes of this merge request with the current and
/// original position of their diff thread, author, and whether they were applied already.
pub struct SuggestionNote {
    pub id: i64,
    pub discussion_id: i64,
    pub author_id: i64,
    pub body: String,
    pub position: Option<Value>,
    pub original_position: Option<Value>,
    pub applied: bool,
    pub outdated: bool,
}

pub async fn suggestion_notes(db: &PgPool, mr: i64, ids: &[i64]) -> Result<Vec<SuggestionNote>> {
    sqlx::query_as!(
        SuggestionNote,
        r#"SELECT n.id,n.discussion_id,n.author_id,n.body_md AS body,f.position,f.original_position,
        (n.suggestion_applied_at IS NOT NULL) AS "applied!",d.outdated
        FROM notes n JOIN discussions d ON d.id=n.discussion_id
        CROSS JOIN LATERAL (SELECT position,original_position FROM notes
            WHERE discussion_id=d.id ORDER BY id LIMIT 1) f
        WHERE n.id=ANY($2) AND d.noteable_type='mr' AND d.noteable_id=$1 AND NOT n.system
        ORDER BY n.id"#,
        mr,
        ids
    )
    .fetch_all(db)
    .await
}

/// Mark notes applied and resolve their threads.
pub async fn applied(db: &mut PgConnection, notes: &[i64], actor: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE notes SET suggestion_applied_at=now() WHERE id=ANY($1)",
        notes
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "UPDATE discussions d SET resolved_at=now(),resolved_by_id=$2,updated_at=now()
        FROM notes n WHERE n.discussion_id=d.id AND n.id=ANY($1) AND d.resolvable AND d.resolved_at IS NULL",
        notes,
        actor
    )
    .execute(db)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Merge lock and result.

/// Take the merge lock: `opened` → `locked` while the head is still `head`. A lock older
/// than five minutes is stale (a crashed merge) and can be taken over. Returns false when
/// another merge holds it or the merge request changed.
pub async fn lock_for_merge(pool: &PgPool, mr: i64, head: &str) -> Result<bool> {
    Ok(sqlx::query!(
        "UPDATE merge_requests SET state='locked',locked_at=now()
        WHERE id=$1 AND head_sha=$2
        AND (state='opened' OR (state='locked' AND locked_at<now()-interval '5 minutes'))",
        mr,
        head
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub async fn unlock(pool: &PgPool, mr: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE merge_requests SET state='opened',locked_at=NULL WHERE id=$1 AND state='locked'",
        mr
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Record the merge. `actor = None` for a merge detected on push ("merged manually").
pub async fn mark_merged(
    db: &mut PgConnection,
    mr: i64,
    actor: Option<i64>,
    merge_commit: Option<&str>,
) -> Result<bool> {
    Ok(sqlx::query!(
        "UPDATE merge_requests SET state='merged',locked_at=NULL,merged_at=now(),merge_user_id=$2,
        merge_commit_sha=$3,updated_at=now() WHERE id=$1 AND state IN ('opened','locked')",
        mr,
        actor,
        merge_commit
    )
    .execute(db)
    .await?
    .rows_affected()
        == 1)
}

// ---------------------------------------------------------------------------------------
// Closing issues and references.

/// Replace the issues this merge request closes.
pub async fn set_closing_issues(db: &mut PgConnection, mr: i64, issues: &[i64]) -> Result<()> {
    sqlx::query!(
        "DELETE FROM mr_closing_issues WHERE mr_id=$1 AND issue_id<>ALL($2)",
        mr,
        issues
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "INSERT INTO mr_closing_issues(mr_id,issue_id) SELECT $1,unnest($2::bigint[]) ON CONFLICT DO NOTHING",
        mr,
        issues
    )
    .execute(db)
    .await?;
    Ok(())
}

pub struct ClosingIssue {
    pub mr_id: i64,
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
    pub project_path: String,
    pub title: String,
    pub state: String,
}

/// The issues each merge request closes that `viewer` can read.
pub async fn closing_issues(pool: &PgPool, viewer: i64, mrs: &[i64]) -> Result<Vec<ClosingIssue>> {
    sqlx::query_as!(
        ClosingIssue,
        r#"SELECT c.mr_id,i.id,i.iid,i.project_id,p.full_path::text AS "project_path!",i.title,i.state
        FROM mr_closing_issues c JOIN issues i ON i.id=c.issue_id JOIN projects p ON p.id=i.project_id
        WHERE c.mr_id=ANY($2) AND issue_visible($1,i.id) ORDER BY c.mr_id,i.project_id,i.iid"#,
        viewer,
        mrs
    )
    .fetch_all(pool)
    .await
}

pub struct Closable {
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
}

/// Open closing issues of a merged merge request that `merger` may close (Reporter+ in
/// the issue's project, or the issue's author or an assignee), locked for the update.
pub async fn closable(db: &mut PgConnection, mr: i64, merger: i64) -> Result<Vec<Closable>> {
    sqlx::query_as!(
        Closable,
        "SELECT i.id,i.iid,i.project_id FROM mr_closing_issues c JOIN issues i ON i.id=c.issue_id
        JOIN projects p ON p.id=i.project_id AND p.deleted_at IS NULL AND p.archived_at IS NULL
        WHERE c.mr_id=$1 AND i.state='opened' AND issue_visible($2,i.id)
        AND (effective_level($2,p.namespace_id,p.id)>=20 OR i.author_id=$2
             OR EXISTS(SELECT 1 FROM issue_assignees a WHERE a.issue_id=i.id AND a.user_id=$2))
        ORDER BY i.id FOR UPDATE OF i",
        mr,
        merger
    )
    .fetch_all(db)
    .await
}

/// Close issues on merge.
pub async fn close_issues(db: &mut PgConnection, ids: &[i64], actor: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE issues SET state='closed',closed_at=now(),closed_by_id=$2,updated_at=now()
        WHERE id=ANY($1) AND state='opened'",
        ids,
        actor
    )
    .execute(db)
    .await?;
    Ok(())
}

pub use crate::issues::Target;

/// Merge requests named by `(project path or '' for the source project, iid)` pairs that
/// `viewer` can read, excluding `exclude`.
pub async fn referenced(
    db: &mut PgConnection,
    viewer: i64,
    project_id: i64,
    paths: &[String],
    iids: &[i64],
    exclude: i64,
) -> Result<Vec<Target>> {
    sqlx::query_as!(
        Target,
        "SELECT DISTINCT m.id,m.project_id FROM unnest($3::text[],$4::bigint[]) AS r(path,iid)
        JOIN projects p ON p.id=CASE WHEN r.path='' THEN $2
            ELSE (SELECT q.id FROM projects q WHERE q.full_path=r.path::citext) END
        JOIN merge_requests m ON m.project_id=p.id AND m.iid=r.iid
        WHERE p.deleted_at IS NULL AND m.id<>$5 AND mr_visible($1,m.id)",
        viewer,
        project_id,
        paths,
        iids,
        exclude
    )
    .fetch_all(db)
    .await
}

// ---------------------------------------------------------------------------------------
// Viewed files.

pub struct Viewed {
    pub path: String,
    pub blob_sha: String,
}

pub async fn viewed(pool: &PgPool, mr: i64, user: i64) -> Result<Vec<Viewed>> {
    sqlx::query_as!(
        Viewed,
        "SELECT path,blob_sha FROM mr_file_views WHERE mr_id=$1 AND user_id=$2 ORDER BY path LIMIT 10000",
        mr,
        user
    )
    .fetch_all(pool)
    .await
}

/// Mark (with a blob) or unmark (`None`) files as viewed.
pub async fn set_viewed(
    pool: &PgPool,
    mr: i64,
    user: i64,
    head: &str,
    paths: &[String],
    blobs: &[Option<String>],
) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "DELETE FROM mr_file_views WHERE mr_id=$1 AND user_id=$2 AND path=ANY($3)",
        mr,
        user,
        paths
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO mr_file_views(mr_id,user_id,path,head_sha,blob_sha)
        SELECT $1,$2,t.path,$3,t.blob FROM unnest($4::text[],$5::text[]) AS t(path,blob) WHERE t.blob IS NOT NULL",
        mr,
        user,
        head,
        paths,
        blobs as &[Option<String>]
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

// ---------------------------------------------------------------------------------------
// Commit identities.

pub struct Identity {
    pub id: i64,
    pub name: String,
    pub email: String,
}

/// Name and primary email of users, for commits BiGit creates on their behalf.
pub async fn identities(pool: &PgPool, ids: &[i64]) -> Result<Vec<Identity>> {
    sqlx::query_as!(
        Identity,
        r#"SELECT id,name,email::text AS "email!" FROM users WHERE id=ANY($1)"#,
        ids
    )
    .fetch_all(pool)
    .await
}

/// Audit a merge in the transaction that records it.
pub async fn audit_merge(
    db: &mut PgConnection,
    actor: i64,
    project_id: i64,
    details: &Value,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
        VALUES($1,'merge_request.merge','project',$2,$3)",
        actor,
        project_id,
        details
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Replace a merge request's description only if it is still `expected`.
pub async fn set_description_if(
    db: &mut PgConnection,
    id: i64,
    expected: &str,
    description: &str,
) -> Result<bool> {
    Ok(sqlx::query!(
        "UPDATE merge_requests SET description_md=$3,updated_at=now()
        WHERE id=$1 AND description_md=$2",
        id,
        expected,
        description
    )
    .execute(db)
    .await?
    .rows_affected()
        == 1)
}

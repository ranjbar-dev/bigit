//! Issue and merge request lists of a group: every project in the group and its
//! subgroups that the viewer can read, with the project lists' filters, orderings and
//! keyset cursors.
//!
//! The visible projects are resolved once (`v`, materialized; the viewer's level comes
//! from `group_grants`, expanded once per request, and direct project memberships, which
//! is what `effective_level` computes per project), then each contributes at
//! most one page of rows through an index range scan in a `LATERAL` subquery
//! (`issue_group_pages`/`mr_group_pages` for creation order, `*_pages_updated` for update
//! order), and the pages are merged. A page therefore reads at most
//! `visible projects x page size` rows however deep the cursor is. Created order pages by
//! id (within a project id and iid grow together); updated order by `(updated_at, id)`.
//! Confidential issues follow `issue_visible`: Reporter+ in their project, the author or
//! an assignee.
use crate::issues::{After, Issue, Order, Presence};
use crate::merge_requests::MergeRequest;
use sqlx::{PgPool, Result};

pub struct IssueFilter<'a> {
    /// The group's namespace.
    pub namespace_id: i64,
    pub viewer: i64,
    pub state: Option<&'a str>,
    pub confidential: Option<bool>,
    pub author_id: Option<i64>,
    pub assignee: Presence,
    pub assignee_id: Option<i64>,
    pub labels: &'a [String],
    pub label_presence: Presence,
    pub milestone: Presence,
    pub milestone_title: Option<&'a str>,
    /// A complete ILIKE pattern with wildcards escaped.
    pub search: Option<&'a str>,
}

pub struct MrFilter<'a> {
    /// The group's namespace.
    pub namespace_id: i64,
    pub viewer: i64,
    /// `opened` (includes `locked`), `closed`, `merged`, `locked` or `None` for all.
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
    pub search: Option<&'a str>,
}

// `$inner` ends the per-project subquery (keyset condition, order, limit), `$outer`
// merges the pages. SQL stays a literal.
macro_rules! issues {
    ($inner:literal, $outer:literal, $f:expr $(, $arg:expr)*) => {
        issue_query!(
            Issue,
            r#"SELECT i.id AS "id!",i.iid AS "iid!",i.project_id AS "project_id!",i.title AS "title!",
            i.description_md AS "description!",i.state AS "state!",i.confidential AS "confidential!",
            i.author_id AS "author_id!",i.milestone_id,to_char(i.due_date,'YYYY-MM-DD') AS due_date,
            to_char(i.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
            to_char(i.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
            to_char(i.closed_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS closed_at,
            i.closed_by_id,(extract(epoch FROM i.updated_at)*1000000)::bigint AS "updated_key!""#,
            $inner,
            $outer,
            $f
            $(, $arg)*
        )
    };
}

// The visible projects and the per-project filtered issues; `$select` reads `i`.
macro_rules! issue_query {
    ($ty:ident, $select:literal, $inner:literal, $outer:literal, $f:expr $(, $arg:expr)*) => {
        sqlx::query_as!(
            $ty,
            r#"WITH RECURSIVE tree(id) AS (
                SELECT $1::bigint
                UNION ALL
                SELECT n.id FROM tree t JOIN namespaces n ON n.parent_id=t.id
                JOIN groups g ON g.namespace_id=n.id AND g.deleted_at IS NULL
            ), v AS MATERIALIZED (
                SELECT p.id,p.namespace_id,greatest(g.level,m.access_level,0) AS level FROM tree t
                JOIN projects p ON p.namespace_id=t.id AND p.deleted_at IS NULL AND p.issues_enabled
                LEFT JOIN group_grants($2) g ON g.namespace_id=p.namespace_id
                LEFT JOIN members m ON m.source_type='project' AND m.source_id=p.id AND m.user_id=$2
                     AND (m.expires_at IS NULL OR m.expires_at>now())
                WHERE greatest(g.level,m.access_level,0)>=10 OR p.visibility='internal'
            )
            "# + $select + r#"
            FROM v CROSS JOIN LATERAL (
                SELECT i.* FROM issues i WHERE i.project_id=v.id
                AND (NOT i.confidential OR v.level>=20 OR i.author_id=$2
                     OR EXISTS(SELECT 1 FROM issue_assignees a WHERE a.issue_id=i.id AND a.user_id=$2))
                AND ($3::text IS NULL OR i.state=$3)
                AND ($4::bool IS NULL OR i.confidential=$4)
                AND ($5::bigint IS NULL OR i.author_id=$5)
                AND ($6::text IS NULL OR ($6='none') <> EXISTS(SELECT 1 FROM issue_assignees a WHERE a.issue_id=i.id))
                AND ($7::bigint IS NULL OR EXISTS(SELECT 1 FROM issue_assignees a WHERE a.issue_id=i.id AND a.user_id=$7))
                AND (cardinality($8::text[])=0 OR i.id IN (SELECT ll.target_id FROM labels l
                     JOIN labels_links ll ON ll.label_id=l.id AND ll.target_type='issue'
                     WHERE l.title=ANY($8)
                       AND (l.project_id=v.id OR l.group_id=ANY((SELECT ancestor_group_ids(v.namespace_id))::bigint[]))
                     GROUP BY ll.target_id HAVING count(DISTINCT l.title)=cardinality($8::text[])))
                AND ($9::text IS NULL OR ($9='none') <> EXISTS(SELECT 1 FROM labels_links ll
                     WHERE ll.target_type='issue' AND ll.target_id=i.id))
                AND ($10::text IS NULL OR ($10='none')=(i.milestone_id IS NULL))
                AND ($11::text IS NULL OR i.milestone_id IN (SELECT m.id FROM milestones m WHERE m.title=$11
                     AND (m.project_id=v.id OR m.group_id=ANY((SELECT ancestor_group_ids(v.namespace_id))::bigint[]))))
                AND ($12::text IS NULL OR i.title ILIKE $12 OR i.description_md ILIKE $12) "#
                + $inner + ") i " + $outer,
            $f.namespace_id,
            $f.viewer,
            $f.state,
            $f.confidential,
            $f.author_id,
            $f.assignee.param(),
            $f.assignee_id,
            $f.labels,
            $f.label_presence.param(),
            $f.milestone.param(),
            $f.milestone_title,
            $f.search
            $(, $arg)*
        )
    };
}

/// One page of the group's issues. Cursor: the last id (created order) or
/// `(updated_key, id)` (updated order).
pub async fn issues(
    pool: &PgPool,
    f: &IssueFilter<'_>,
    order: Order,
    after: Option<After>,
    limit: i64,
) -> Result<Vec<Issue>> {
    let (key, id) = after.map_or((None, None), |a| (Some(a.key), Some(a.id)));
    match order {
        Order::CreatedDesc => issues!(
            "AND ($13::bigint IS NULL OR i.id<$13) ORDER BY i.id DESC LIMIT $14",
            "ORDER BY i.id DESC LIMIT $14",
            f,
            key,
            limit
        )
        .fetch_all(pool)
        .await,
        Order::CreatedAsc => issues!(
            "AND ($13::bigint IS NULL OR i.id>$13) ORDER BY i.id ASC LIMIT $14",
            "ORDER BY i.id ASC LIMIT $14",
            f,
            key,
            limit
        )
        .fetch_all(pool)
        .await,
        Order::UpdatedDesc => issues!(
            "AND ($13::bigint IS NULL OR (i.updated_at,i.id)<('epoch'::timestamptz+$13*interval '1 microsecond',$14))
            ORDER BY i.updated_at DESC,i.id DESC LIMIT $15",
            "ORDER BY i.updated_at DESC,i.id DESC LIMIT $15",
            f,
            key,
            id,
            limit
        )
        .fetch_all(pool)
        .await,
        Order::UpdatedAsc => issues!(
            "AND ($13::bigint IS NULL OR (i.updated_at,i.id)>('epoch'::timestamptz+$13*interval '1 microsecond',$14))
            ORDER BY i.updated_at ASC,i.id ASC LIMIT $15",
            "ORDER BY i.updated_at ASC,i.id ASC LIMIT $15",
            f,
            key,
            id,
            limit
        )
        .fetch_all(pool)
        .await,
    }
}

macro_rules! merge_requests {
    ($inner:literal, $outer:literal, $f:expr $(, $arg:expr)*) => {
        mr_query!(
            MergeRequest,
            r#"SELECT m.id AS "id!",m.iid AS "iid!",m.project_id AS "project_id!",m.title AS "title!",
            m.description_md AS "description!",m.author_id AS "author_id!",
            m.source_project_id AS "source_project_id!",m.source_branch AS "source_branch!",
            m.target_branch AS "target_branch!",m.state AS "state!",m.draft AS "draft!",
            m.merge_status AS "merge_status!",m.merge_status_target_sha,m.merge_status_head_sha,
            m.conflict_paths AS "conflict_paths!",m.fast_forward AS "fast_forward!",
            m.head_sha AS "head_sha!",m.base_sha AS "base_sha!",m.merge_commit_sha,m.squash AS "squash!",
            m.remove_source_branch AS "remove_source_branch!",m.merge_user_id,
            to_char(m.merged_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS merged_at,
            to_char(m.closed_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS closed_at,
            m.closed_by_id,m.milestone_id,
            to_char(m.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
            to_char(m.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
            (extract(epoch FROM m.updated_at)*1000000)::bigint AS "updated_key!""#,
            $inner,
            $outer,
            $f
            $(, $arg)*
        )
    };
}

// The visible projects and the per-project filtered merge requests; `$select` reads `m`.
macro_rules! mr_query {
    ($ty:ident, $select:literal, $inner:literal, $outer:literal, $f:expr $(, $arg:expr)*) => {
        sqlx::query_as!(
            $ty,
            r#"WITH RECURSIVE tree(id) AS (
                SELECT $1::bigint
                UNION ALL
                SELECT n.id FROM tree t JOIN namespaces n ON n.parent_id=t.id
                JOIN groups g ON g.namespace_id=n.id AND g.deleted_at IS NULL
            ), v AS MATERIALIZED (
                SELECT p.id,p.namespace_id FROM tree t
                JOIN projects p ON p.namespace_id=t.id AND p.deleted_at IS NULL AND p.mrs_enabled
                LEFT JOIN group_grants($2) g ON g.namespace_id=p.namespace_id
                LEFT JOIN members m ON m.source_type='project' AND m.source_id=p.id AND m.user_id=$2
                     AND (m.expires_at IS NULL OR m.expires_at>now())
                WHERE greatest(g.level,m.access_level,0)>=20 OR p.visibility='internal'
            )
            "# + $select + r#"
            FROM v CROSS JOIN LATERAL (
                SELECT m.* FROM merge_requests m WHERE m.project_id=v.id
                AND ($3::text IS NULL OR m.state=$3 OR ($3='opened' AND m.state='locked'))
                AND ($4::bigint IS NULL OR m.author_id=$4)
                AND ($5::text IS NULL OR ($5='none') <> EXISTS(SELECT 1 FROM mr_assignees a WHERE a.mr_id=m.id))
                AND ($6::bigint IS NULL OR EXISTS(SELECT 1 FROM mr_assignees a WHERE a.mr_id=m.id AND a.user_id=$6))
                AND ($7::text IS NULL OR ($7='none') <> EXISTS(SELECT 1 FROM mr_reviewers r WHERE r.mr_id=m.id))
                AND ($8::bigint IS NULL OR EXISTS(SELECT 1 FROM mr_reviewers r WHERE r.mr_id=m.id AND r.user_id=$8))
                AND (cardinality($9::text[])=0 OR m.id IN (SELECT ll.target_id FROM labels l
                     JOIN labels_links ll ON ll.label_id=l.id AND ll.target_type='mr'
                     WHERE l.title=ANY($9)
                       AND (l.project_id=v.id OR l.group_id=ANY((SELECT ancestor_group_ids(v.namespace_id))::bigint[]))
                     GROUP BY ll.target_id HAVING count(DISTINCT l.title)=cardinality($9::text[])))
                AND ($10::text IS NULL OR ($10='none') <> EXISTS(SELECT 1 FROM labels_links ll
                     WHERE ll.target_type='mr' AND ll.target_id=m.id))
                AND ($11::text IS NULL OR ($11='none')=(m.milestone_id IS NULL))
                AND ($12::text IS NULL OR m.milestone_id IN (SELECT ms.id FROM milestones ms WHERE ms.title=$12
                     AND (ms.project_id=v.id OR ms.group_id=ANY((SELECT ancestor_group_ids(v.namespace_id))::bigint[]))))
                AND ($13::bool IS NULL OR m.draft=$13)
                AND ($14::text IS NULL OR m.source_branch=$14)
                AND ($15::text IS NULL OR m.target_branch=$15)
                AND ($16::text IS NULL OR m.title ILIKE $16 OR m.description_md ILIKE $16) "#
                + $inner + ") m " + $outer,
            $f.namespace_id,
            $f.viewer,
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
            $f.target_branch,
            $f.search
            $(, $arg)*
        )
    };
}

/// One page of the group's merge requests (same cursors as `issues`).
pub async fn merge_requests(
    pool: &PgPool,
    f: &MrFilter<'_>,
    order: Order,
    after: Option<After>,
    limit: i64,
) -> Result<Vec<MergeRequest>> {
    let (key, id) = after.map_or((None, None), |a| (Some(a.key), Some(a.id)));
    match order {
        Order::CreatedDesc => merge_requests!(
            "AND ($17::bigint IS NULL OR m.id<$17) ORDER BY m.id DESC LIMIT $18",
            "ORDER BY m.id DESC LIMIT $18",
            f,
            key,
            limit
        )
        .fetch_all(pool)
        .await,
        Order::CreatedAsc => merge_requests!(
            "AND ($17::bigint IS NULL OR m.id>$17) ORDER BY m.id ASC LIMIT $18",
            "ORDER BY m.id ASC LIMIT $18",
            f,
            key,
            limit
        )
        .fetch_all(pool)
        .await,
        Order::UpdatedDesc => merge_requests!(
            "AND ($17::bigint IS NULL OR (m.updated_at,m.id)<('epoch'::timestamptz+$17*interval '1 microsecond',$18))
            ORDER BY m.updated_at DESC,m.id DESC LIMIT $19",
            "ORDER BY m.updated_at DESC,m.id DESC LIMIT $19",
            f,
            key,
            id,
            limit
        )
        .fetch_all(pool)
        .await,
        Order::UpdatedAsc => merge_requests!(
            "AND ($17::bigint IS NULL OR (m.updated_at,m.id)>('epoch'::timestamptz+$17*interval '1 microsecond',$18))
            ORDER BY m.updated_at ASC,m.id ASC LIMIT $19",
            "ORDER BY m.updated_at ASC,m.id ASC LIMIT $19",
            f,
            key,
            id,
            limit
        )
        .fetch_all(pool)
        .await,
    }
}

pub struct IssueCounts {
    pub opened: i64,
    pub closed: i64,
}

/// Counts for the group issue list tabs under the same filters and visibility (the state
/// filter is ignored).
pub async fn issue_statistics(pool: &PgPool, f: &IssueFilter<'_>) -> Result<IssueCounts> {
    let f = IssueFilter { state: None, ..*f };
    issue_query!(
        IssueCounts,
        r#"SELECT count(*) FILTER (WHERE i.state='opened') AS "opened!",
        count(*) FILTER (WHERE i.state='closed') AS "closed!""#,
        "",
        "",
        f
    )
    .fetch_one(pool)
    .await
}

pub struct MrCounts {
    pub opened: i64,
    pub merged: i64,
    pub closed: i64,
}

/// Counts for the group merge request list tabs (`opened` includes `locked`; the state
/// filter is ignored).
pub async fn mr_statistics(pool: &PgPool, f: &MrFilter<'_>) -> Result<MrCounts> {
    let f = MrFilter { state: None, ..*f };
    mr_query!(
        MrCounts,
        r#"SELECT count(*) FILTER (WHERE m.state IN ('opened','locked')) AS "opened!",
        count(*) FILTER (WHERE m.state='merged') AS "merged!",
        count(*) FILTER (WHERE m.state='closed') AS "closed!""#,
        "",
        "",
        f
    )
    .fetch_one(pool)
    .await
}

pub struct ProjectPath {
    pub id: i64,
    pub full_path: String,
}

/// Full paths of the projects on a list page.
pub async fn project_paths(pool: &PgPool, ids: &[i64]) -> Result<Vec<ProjectPath>> {
    sqlx::query_as!(
        ProjectPath,
        r#"SELECT id,full_path::text AS "full_path!" FROM projects WHERE id=ANY($1)"#,
        ids
    )
    .fetch_all(pool)
    .await
}

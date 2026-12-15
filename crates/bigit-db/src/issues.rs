//! Issues: project scope lookup, keyset-paginated filtered lists, statistics, and the
//! row-level primitives the issue service composes inside one transaction.
//! Related data for a page (users, labels, assignees, milestones, counts) is loaded with
//! one set-based query each, never per row.
use sqlx::{PgConnection, PgPool, Result};

/// The project an issue endpoint addresses, with the viewer's effective access level.
pub struct Scope {
    pub id: i64,
    pub namespace_id: i64,
    pub full_path: String,
    pub visibility: String,
    pub archived: bool,
    pub issues_enabled: bool,
    pub level: i16,
}

pub async fn scope(
    pool: &PgPool,
    viewer: i64,
    id: Option<i64>,
    path: Option<&str>,
) -> Result<Option<Scope>> {
    sqlx::query_as!(
        Scope,
        r#"SELECT id,namespace_id,full_path::text AS "full_path!",visibility,
        (archived_at IS NOT NULL) AS "archived!",issues_enabled,
        effective_level($1,namespace_id,id) AS "level!"
        FROM projects WHERE deleted_at IS NULL AND (id=$2 OR full_path=$3::text::citext)"#,
        viewer,
        id,
        path
    )
    .fetch_optional(pool)
    .await
}

pub struct Issue {
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
    pub title: String,
    pub description: String,
    pub state: String,
    pub confidential: bool,
    pub author_id: i64,
    pub milestone_id: Option<i64>,
    pub due_date: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
    pub closed_by_id: Option<i64>,
    /// Microseconds since the epoch of `updated_at`, for keyset cursors.
    pub updated_key: i64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Ignore,
    None,
    Any,
}
impl Presence {
    pub(crate) fn param(self) -> Option<&'static str> {
        match self {
            Self::Ignore => None,
            Self::None => Some("none"),
            Self::Any => Some("any"),
        }
    }
}

/// Filters for issue lists and statistics. `see_confidential` is true for Reporter+.
pub struct Filter<'a> {
    pub project_id: i64,
    pub namespace_id: i64,
    pub viewer: i64,
    pub see_confidential: bool,
    pub state: Option<&'a str>,
    pub confidential: Option<bool>,
    pub author_id: Option<i64>,
    pub assignee: Presence,
    pub assignee_id: Option<i64>,
    /// Every listed label title must be present.
    pub labels: &'a [String],
    pub label_presence: Presence,
    pub milestone: Presence,
    pub milestone_title: Option<&'a str>,
    /// A complete ILIKE pattern with wildcards escaped.
    pub search: Option<&'a str>,
}

pub enum Order {
    CreatedDesc,
    CreatedAsc,
    UpdatedDesc,
    UpdatedAsc,
}

/// Cursor: the last row's iid (created order) or (updated_key, id) (updated order).
pub struct After {
    pub key: i64,
    pub id: i64,
}

// One filter text shared by the list variants and statistics (SQL stays a literal).
macro_rules! filtered {
    ($out:path, $select:literal, $tail:literal, $f:expr $(, $arg:expr)*) => {
        sqlx::query_as!(
            $out,
            $select
                + " FROM issues i WHERE i.project_id=$1
                AND (NOT i.confidential OR $2 OR i.author_id=$3
                     OR EXISTS(SELECT 1 FROM issue_assignees a WHERE a.issue_id=i.id AND a.user_id=$3))
                AND ($4::text IS NULL OR i.state=$4)
                AND ($5::bool IS NULL OR i.confidential=$5)
                AND ($6::bigint IS NULL OR i.author_id=$6)
                AND ($7::text IS NULL OR ($7='none') <> EXISTS(SELECT 1 FROM issue_assignees a WHERE a.issue_id=i.id))
                AND ($8::bigint IS NULL OR EXISTS(SELECT 1 FROM issue_assignees a WHERE a.issue_id=i.id AND a.user_id=$8))
                AND (cardinality($9::text[])=0 OR i.id IN (SELECT ll.target_id FROM labels l
                     JOIN labels_links ll ON ll.label_id=l.id AND ll.target_type='issue'
                     WHERE l.title=ANY($9)
                       AND (l.project_id=$1 OR l.group_id=ANY((SELECT ancestor_group_ids($13))::bigint[]))
                     GROUP BY ll.target_id HAVING count(DISTINCT l.title)=cardinality($9::text[])))
                AND ($10::text IS NULL OR ($10='none') <> EXISTS(SELECT 1 FROM labels_links ll
                     WHERE ll.target_type='issue' AND ll.target_id=i.id))
                AND ($11::text IS NULL OR ($11='none')=(i.milestone_id IS NULL))
                AND ($12::text IS NULL OR i.milestone_id IN (SELECT m.id FROM milestones m WHERE m.title=$12
                     AND (m.project_id=$1 OR m.group_id=ANY((SELECT ancestor_group_ids($13))::bigint[]))))
                AND ($14::text IS NULL OR i.title ILIKE $14 OR i.description_md ILIKE $14) "
                + $tail,
            $f.project_id,
            $f.see_confidential,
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
            $f.namespace_id,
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
) -> Result<Vec<Issue>> {
    let (key, id) = after.map_or((None, None), |a| (Some(a.key), Some(a.id)));
    match order {
        Order::CreatedDesc => {
            filtered!(Issue, r#"SELECT i.id,i.iid,i.project_id,i.title,i.description_md AS description,i.state,i.confidential,
        i.author_id,i.milestone_id,to_char(i.due_date,'YYYY-MM-DD') AS due_date,
        to_char(i.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(i.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
        to_char(i.closed_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS closed_at,
        i.closed_by_id,(extract(epoch FROM i.updated_at)*1000000)::bigint AS "updated_key!""#,
                "AND ($15::bigint IS NULL OR i.iid<$15) ORDER BY i.iid DESC LIMIT $16",
                f, key, limit)
            .fetch_all(pool)
            .await
        }
        Order::CreatedAsc => {
            filtered!(Issue, r#"SELECT i.id,i.iid,i.project_id,i.title,i.description_md AS description,i.state,i.confidential,
        i.author_id,i.milestone_id,to_char(i.due_date,'YYYY-MM-DD') AS due_date,
        to_char(i.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(i.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
        to_char(i.closed_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS closed_at,
        i.closed_by_id,(extract(epoch FROM i.updated_at)*1000000)::bigint AS "updated_key!""#,
                "AND ($15::bigint IS NULL OR i.iid>$15) ORDER BY i.iid ASC LIMIT $16",
                f, key, limit)
            .fetch_all(pool)
            .await
        }
        Order::UpdatedDesc => {
            filtered!(Issue, r#"SELECT i.id,i.iid,i.project_id,i.title,i.description_md AS description,i.state,i.confidential,
        i.author_id,i.milestone_id,to_char(i.due_date,'YYYY-MM-DD') AS due_date,
        to_char(i.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(i.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
        to_char(i.closed_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS closed_at,
        i.closed_by_id,(extract(epoch FROM i.updated_at)*1000000)::bigint AS "updated_key!""#,
                "AND ($15::bigint IS NULL OR (i.updated_at,i.id)<('epoch'::timestamptz+$15*interval '1 microsecond',$16))
                ORDER BY i.updated_at DESC,i.id DESC LIMIT $17",
                f, key, id, limit)
            .fetch_all(pool)
            .await
        }
        Order::UpdatedAsc => {
            filtered!(Issue, r#"SELECT i.id,i.iid,i.project_id,i.title,i.description_md AS description,i.state,i.confidential,
        i.author_id,i.milestone_id,to_char(i.due_date,'YYYY-MM-DD') AS due_date,
        to_char(i.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(i.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
        to_char(i.closed_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS closed_at,
        i.closed_by_id,(extract(epoch FROM i.updated_at)*1000000)::bigint AS "updated_key!""#,
                "AND ($15::bigint IS NULL OR (i.updated_at,i.id)>('epoch'::timestamptz+$15*interval '1 microsecond',$16))
                ORDER BY i.updated_at ASC,i.id ASC LIMIT $17",
                f, key, id, limit)
            .fetch_all(pool)
            .await
        }
    }
}

pub struct Statistics {
    pub opened: i64,
    pub closed: i64,
}

/// Counts for the list tabs under the same filters (the state filter is ignored).
pub async fn statistics(pool: &PgPool, f: &Filter<'_>) -> Result<Statistics> {
    let f = Filter { state: None, ..*f };
    filtered!(
        Statistics,
        r#"SELECT count(*) FILTER (WHERE i.state='opened') AS "opened!",
        count(*) FILTER (WHERE i.state='closed') AS "closed!""#,
        "",
        f
    )
    .fetch_one(pool)
    .await
}

/// One issue and whether the viewer is its author or an assignee.
pub async fn get(
    pool: &PgPool,
    project_id: i64,
    iid: i64,
    viewer: i64,
) -> Result<Option<(Issue, bool)>> {
    let Some(issue) = sqlx::query_as!(
        Issue,
        r#"SELECT i.id,i.iid,i.project_id,i.title,i.description_md AS description,i.state,i.confidential,
        i.author_id,i.milestone_id,to_char(i.due_date,'YYYY-MM-DD') AS due_date,
        to_char(i.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(i.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
        to_char(i.closed_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS closed_at,
        i.closed_by_id,(extract(epoch FROM i.updated_at)*1000000)::bigint AS "updated_key!"
        FROM issues i WHERE i.project_id=$1 AND i.iid=$2"#,
        project_id,
        iid
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let involved = involved(pool, issue.id, issue.author_id, viewer).await?;
    Ok(Some((issue, involved)))
}

async fn involved(pool: &PgPool, issue: i64, author: i64, viewer: i64) -> Result<bool> {
    if author == viewer {
        return Ok(true);
    }
    sqlx::query_scalar!(
        r#"SELECT EXISTS(SELECT 1 FROM issue_assignees WHERE issue_id=$1 AND user_id=$2) AS "e!""#,
        issue,
        viewer
    )
    .fetch_one(pool)
    .await
}

/// Resolve a username to an account id (filters by author or assignee).
pub async fn user_id(pool: &PgPool, username: &str) -> Result<Option<i64>> {
    sqlx::query_scalar!(
        "SELECT id FROM users WHERE username=$1::text::citext",
        username
    )
    .fetch_optional(pool)
    .await
}

// ---------------------------------------------------------------------------------------
// Set-based loads for a page of issues (and for merge requests via `target_type`).

pub struct UserRef {
    pub id: i64,
    pub username: String,
    pub name: String,
    pub avatar_path: Option<String>,
    pub is_bot: bool,
}

/// A Git identity matched to an account.
pub struct EmailUser {
    /// The matched address, lowercased.
    pub email: String,
    pub user: UserRef,
}

/// Active users owning one of `emails` as a **verified** address (primary or secondary),
/// for showing commit authors and committers. One statement for a whole page of commits;
/// served by the unique index on `user_emails.email`. Unverified addresses never match,
/// so nobody can claim another person's commits by adding their address.
pub async fn by_verified_emails(pool: &PgPool, emails: &[String]) -> Result<Vec<EmailUser>> {
    if emails.is_empty() {
        return Ok(vec![]);
    }
    let rows = sqlx::query!(
        r#"SELECT lower(e.email::text) AS "email!",u.id,u.username::text AS "username!",u.name,
        u.avatar_path,u.is_bot
        FROM user_emails e JOIN users u ON u.id=e.user_id
        WHERE e.email=ANY($1::text[]::citext[]) AND e.verified_at IS NOT NULL
        AND u.state='active'"#,
        emails
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| EmailUser {
            email: r.email,
            user: UserRef {
                id: r.id,
                username: r.username,
                name: r.name,
                avatar_path: r.avatar_path,
                is_bot: r.is_bot,
            },
        })
        .collect())
}

/// Leave the direct members of this group or project out of a lookup.
#[derive(Clone, Copy)]
pub struct Exclude<'a> {
    pub source_type: &'a str,
    pub source_id: i64,
}

/// Active, non-bot users for pickers, ordered by lowercased username in byte order
/// (`USING ~<~`, the order of the `users_lookup_username` text_pattern_ops index) and
/// paged by that key (`after`, exclusive). A non-empty `prefix` (lowercased by the caller)
/// keeps users whose username or name starts with it; byte-wise ranges so the
/// `users_lookup_*` indexes serve it with a generic plan too. An empty prefix walks the
/// username index in order from the cursor (an index condition: every username is
/// non-empty, so `~>~ ''` holds for the first page) and stops after `limit` rows. `exclude` drops the direct
/// members of one group or project (an anti-join on the membership key).
pub async fn lookup(
    pool: &PgPool,
    prefix: &str,
    after: Option<&str>,
    exclude: Option<Exclude<'_>>,
    limit: i64,
) -> Result<Vec<UserRef>> {
    let (kind, source) = exclude.map_or((None, None), |e| (Some(e.source_type), Some(e.source_id)));
    if prefix.is_empty() {
        return sqlx::query_as!(
            UserRef,
            r#"SELECT u.id,u.username::text AS "username!",u.name,u.avatar_path,u.is_bot FROM users u
            WHERE u.state='active' AND NOT u.is_bot
            AND lower(u.username::text) ~>~ coalesce($1::text,'')
            AND ($2::text IS NULL OR NOT EXISTS (SELECT FROM members m
                WHERE m.source_type=$2 AND m.source_id=$3 AND m.user_id=u.id))
            ORDER BY lower(u.username::text) USING ~<~ LIMIT $4"#,
            after,
            kind,
            source,
            limit
        )
        .fetch_all(pool)
        .await;
    }
    sqlx::query_as!(
        UserRef,
        r#"SELECT u.id,u.username::text AS "username!",u.name,u.avatar_path,u.is_bot FROM users u
        WHERE u.state='active' AND NOT u.is_bot
        AND ((lower(u.username::text) ~>=~ $1 AND lower(u.username::text) ~<~ ($1 || chr(1114111)))
          OR (lower(u.name) ~>=~ $1 AND lower(u.name) ~<~ ($1 || chr(1114111))))
        AND lower(u.username::text) ~>~ coalesce($2::text,'')
        AND ($3::text IS NULL OR NOT EXISTS (SELECT FROM members m
            WHERE m.source_type=$3 AND m.source_id=$4 AND m.user_id=u.id))
        ORDER BY lower(u.username::text) USING ~<~ LIMIT $5"#,
        prefix,
        after,
        kind,
        source,
        limit
    )
    .fetch_all(pool)
    .await
}

pub async fn users(pool: &PgPool, ids: &[i64]) -> Result<Vec<UserRef>> {
    sqlx::query_as!(
        UserRef,
        r#"SELECT id,username::text AS "username!",name,avatar_path,is_bot FROM users WHERE id=ANY($1)"#,
        ids
    )
    .fetch_all(pool)
    .await
}

pub struct Assignee {
    pub issue_id: i64,
    pub user_id: i64,
}

pub async fn assignees(pool: &PgPool, issues: &[i64]) -> Result<Vec<Assignee>> {
    sqlx::query_as!(
        Assignee,
        "SELECT issue_id,user_id FROM issue_assignees WHERE issue_id=ANY($1) ORDER BY issue_id,created_at,user_id",
        issues
    )
    .fetch_all(pool)
    .await
}

pub struct LabelLink {
    pub target_id: i64,
    pub id: i64,
    pub title: String,
    pub color: String,
    pub description: String,
    pub project_id: Option<i64>,
    pub group_id: Option<i64>,
}

pub async fn labels(pool: &PgPool, target_type: &str, targets: &[i64]) -> Result<Vec<LabelLink>> {
    sqlx::query_as!(
        LabelLink,
        "SELECT ll.target_id,l.id,l.title,l.color,l.description,l.project_id,l.group_id
        FROM labels_links ll JOIN labels l ON l.id=ll.label_id
        WHERE ll.target_type=$1 AND ll.target_id=ANY($2) ORDER BY ll.target_id,l.title,l.id",
        target_type,
        targets
    )
    .fetch_all(pool)
    .await
}

pub struct Count {
    pub id: i64,
    pub count: i64,
}

/// User (non-system) notes per noteable.
pub async fn note_counts(pool: &PgPool, kind: &str, ids: &[i64]) -> Result<Vec<Count>> {
    sqlx::query_as!(
        Count,
        r#"SELECT d.noteable_id AS id,count(*) AS "count!" FROM discussions d
        JOIN notes n ON n.discussion_id=d.id AND NOT n.system
        WHERE d.noteable_type=$1 AND d.noteable_id=ANY($2) GROUP BY d.noteable_id"#,
        kind,
        ids
    )
    .fetch_all(pool)
    .await
}

pub struct Votes {
    pub id: i64,
    pub upvotes: i64,
    pub downvotes: i64,
}

pub async fn votes(pool: &PgPool, kind: &str, ids: &[i64]) -> Result<Vec<Votes>> {
    sqlx::query_as!(
        Votes,
        r#"SELECT target_id AS id,
        count(*) FILTER (WHERE emoji IN ('thumbsup','+1')) AS "upvotes!",
        count(*) FILTER (WHERE emoji IN ('thumbsdown','-1')) AS "downvotes!"
        FROM reactions WHERE target_type=$1 AND target_id=ANY($2)
        AND emoji IN ('thumbsup','+1','thumbsdown','-1') GROUP BY target_id"#,
        kind,
        ids
    )
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------------------
// Transactional primitives.

/// The state of an issue locked for update.
pub struct Locked {
    pub id: i64,
    pub iid: i64,
    pub title: String,
    pub description: String,
    pub state: String,
    pub confidential: bool,
    pub author_id: i64,
    pub milestone_id: Option<i64>,
    pub milestone_title: Option<String>,
    pub due_date: Option<String>,
}

pub async fn lock(db: &mut PgConnection, project_id: i64, iid: i64) -> Result<Option<Locked>> {
    sqlx::query_as!(
        Locked,
        r#"SELECT i.id,i.iid,i.title,i.description_md AS description,i.state,i.confidential,i.author_id,
        i.milestone_id,m.title AS "milestone_title?",to_char(i.due_date,'YYYY-MM-DD') AS due_date
        FROM issues i LEFT JOIN milestones m ON m.id=i.milestone_id
        WHERE i.project_id=$1 AND i.iid=$2 FOR UPDATE OF i"#,
        project_id,
        iid
    )
    .fetch_optional(db)
    .await
}

pub struct Named {
    pub id: i64,
    pub name: String,
}

pub async fn current_labels(db: &mut PgConnection, kind: &str, target: i64) -> Result<Vec<Named>> {
    sqlx::query_as!(
        Named,
        "SELECT l.id,l.title AS name FROM labels_links ll JOIN labels l ON l.id=ll.label_id
        WHERE ll.target_type=$1 AND ll.target_id=$2 ORDER BY ll.created_at,l.id",
        kind,
        target
    )
    .fetch_all(db)
    .await
}

pub async fn current_assignees(db: &mut PgConnection, issue: i64) -> Result<Vec<Named>> {
    sqlx::query_as!(
        Named,
        r#"SELECT u.id,u.username::text AS "name!" FROM issue_assignees a JOIN users u ON u.id=a.user_id
        WHERE a.issue_id=$1 ORDER BY a.created_at,u.id"#,
        issue
    )
    .fetch_all(db)
    .await
}

/// Labels available to a project (its own and its ancestor groups'), by title. A project
/// label wins over a group label with the same title.
pub async fn resolve_labels(
    db: &mut PgConnection,
    project_id: i64,
    namespace_id: i64,
    titles: &[String],
) -> Result<Vec<Named>> {
    sqlx::query_as!(
        Named,
        "SELECT DISTINCT ON (title) id,title AS name FROM labels
        WHERE title=ANY($3) AND (project_id=$1 OR group_id=ANY((SELECT ancestor_group_ids($2))::bigint[]))
        ORDER BY title,project_id NULLS LAST,id",
        project_id,
        namespace_id,
        titles
    )
    .fetch_all(db)
    .await
}

/// Assignable users: active, human, and a member (Guest+) of the project.
pub async fn assignable(
    db: &mut PgConnection,
    project_id: i64,
    namespace_id: i64,
    ids: &[i64],
) -> Result<Vec<Named>> {
    sqlx::query_as!(
        Named,
        r#"SELECT id,username::text AS "name!" FROM users
        WHERE id=ANY($3) AND state='active' AND NOT is_bot AND effective_level(id,$2,$1)>=10"#,
        project_id,
        namespace_id,
        ids
    )
    .fetch_all(db)
    .await
}

/// A milestone usable by the project: its own or one of its ancestor groups'.
pub async fn milestone(
    db: &mut PgConnection,
    project_id: i64,
    namespace_id: i64,
    id: i64,
) -> Result<Option<Named>> {
    sqlx::query_as!(
        Named,
        "SELECT id,title AS name FROM milestones WHERE id=$3
        AND (project_id=$1 OR group_id=ANY((SELECT ancestor_group_ids($2))::bigint[]))",
        project_id,
        namespace_id,
        id
    )
    .fetch_optional(db)
    .await
}

pub struct NewIssue<'a> {
    pub project_id: i64,
    pub author_id: i64,
    pub title: &'a str,
    pub description: &'a str,
    pub confidential: bool,
    pub milestone_id: Option<i64>,
    pub due_date: Option<&'a str>,
}

/// Insert an issue with the next project iid. The iid row stays locked until commit, so
/// concurrent creations in one project serialize and never share an iid.
pub async fn insert(db: &mut PgConnection, issue: &NewIssue<'_>) -> Result<(i64, i64)> {
    let row = sqlx::query!(
        r#"INSERT INTO issues(project_id,iid,title,description_md,author_id,confidential,milestone_id,due_date)
        VALUES($1,next_iid('issues',$1,NULL),$2,$3,$4,$5,$6,$7::text::date) RETURNING id,iid"#,
        issue.project_id,
        issue.title,
        issue.description,
        issue.author_id,
        issue.confidential,
        issue.milestone_id,
        issue.due_date
    )
    .fetch_one(db)
    .await?;
    Ok((row.id, row.iid))
}

pub struct Fields<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub closed: bool,
    pub confidential: bool,
    pub milestone_id: Option<i64>,
    pub due_date: Option<&'a str>,
}

/// Write the final field values. Closing records who and when; reopening clears both.
pub async fn write(db: &mut PgConnection, id: i64, actor: i64, f: &Fields<'_>) -> Result<()> {
    sqlx::query!(
        "UPDATE issues SET title=$3,description_md=$4,
        state=CASE WHEN $5 THEN 'closed' ELSE 'opened' END,
        closed_at=CASE WHEN NOT $5 THEN NULL WHEN state='closed' THEN closed_at ELSE now() END,
        closed_by_id=CASE WHEN NOT $5 THEN NULL WHEN state='closed' THEN closed_by_id ELSE $2 END,
        confidential=$6,milestone_id=$7,due_date=$8::text::date,updated_at=now() WHERE id=$1",
        id,
        actor,
        f.title,
        f.description,
        f.closed,
        f.confidential,
        f.milestone_id,
        f.due_date
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn touch(db: &mut PgConnection, id: i64) -> Result<()> {
    sqlx::query!("UPDATE issues SET updated_at=now() WHERE id=$1", id)
        .execute(db)
        .await?;
    Ok(())
}

/// Replace the label set of an issue or merge request.
pub async fn set_labels(db: &mut PgConnection, kind: &str, target: i64, ids: &[i64]) -> Result<()> {
    sqlx::query!(
        "DELETE FROM labels_links WHERE target_type=$1 AND target_id=$2 AND label_id<>ALL($3)",
        kind,
        target,
        ids
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "INSERT INTO labels_links(label_id,target_type,target_id)
        SELECT unnest($3::bigint[]),$1,$2 ON CONFLICT DO NOTHING",
        kind,
        target,
        ids
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn set_assignees(db: &mut PgConnection, issue: i64, ids: &[i64]) -> Result<()> {
    sqlx::query!(
        "DELETE FROM issue_assignees WHERE issue_id=$1 AND user_id<>ALL($2)",
        issue,
        ids
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "INSERT INTO issue_assignees(issue_id,user_id)
        SELECT $1,u FROM unnest($2::bigint[]) WITH ORDINALITY AS t(u,n) ORDER BY n ON CONFLICT DO NOTHING",
        issue,
        ids
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Activity feed entry (`events`), written in the transaction of the change.
pub async fn event(
    db: &mut PgConnection,
    actor: i64,
    project: i64,
    action: &str,
    target_type: &str,
    target: i64,
    data: serde_json::Value,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO events(actor_id,project_id,action,target_type,target_id,data) VALUES($1,$2,$3,$4,$5,$6)",
        actor,
        project,
        action,
        target_type,
        target,
        data
    )
    .execute(db)
    .await?;
    Ok(())
}

pub struct Target {
    pub id: i64,
    pub project_id: i64,
}

/// Issues named by `(project path or '' for the source project, iid)` pairs that `viewer`
/// can read, excluding `exclude`.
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
        "SELECT DISTINCT i.id,i.project_id FROM unnest($3::text[],$4::bigint[]) AS r(path,iid)
        JOIN projects p ON p.id=CASE WHEN r.path='' THEN $2
            ELSE (SELECT q.id FROM projects q WHERE q.full_path=r.path::citext) END
        JOIN issues i ON i.project_id=p.id AND i.iid=r.iid
        WHERE p.deleted_at IS NULL AND i.id<>$5 AND issue_visible($1,i.id)",
        viewer,
        project_id,
        paths,
        iids,
        exclude
    )
    .fetch_all(db)
    .await
}

#[cfg(test)]
mod tests;

/// Replace an issue's description only if it is still `expected` (task-list toggles).
pub async fn set_description_if(
    db: &mut PgConnection,
    id: i64,
    expected: &str,
    description: &str,
) -> Result<bool> {
    Ok(sqlx::query!(
        "UPDATE issues SET description_md=$3,updated_at=now() WHERE id=$1 AND description_md=$2",
        id,
        expected,
        description
    )
    .execute(db)
    .await?
    .rows_affected()
        == 1)
}

/// A project member who can be assigned or mentioned: direct or inherited from an
/// ancestor group, with the highest access level.
pub struct AssignableMember {
    pub id: i64,
    pub username: String,
    pub name: String,
    pub avatar_path: Option<String>,
    pub access_level: i16,
}

/// The people who can be picked in a project (`project = Some`) or a group (`None`): active
/// human members of it and of every ancestor group, with their highest access level,
/// ordered by lowercased username in byte order and paged by it (`after`, exclusive).
/// `namespace_id` is the project's namespace or the group's own. `pattern` is an ILIKE
/// pattern on username or name. One statement: the memberships are read per source
/// through the membership key (a lateral join over at most eleven sources, materialized
/// so a generic plan cannot start from the users table), then joined to their users.
pub async fn assignable_users(
    pool: &PgPool,
    project: Option<i64>,
    namespace_id: i64,
    pattern: Option<&str>,
    after: Option<&str>,
    limit: i64,
) -> Result<Vec<AssignableMember>> {
    sqlx::query_as!(
        AssignableMember,
        r#"WITH RECURSIVE ancestors(id,parent_id) AS (
            SELECT id,parent_id FROM namespaces WHERE id=$2
            UNION ALL
            SELECT n.id,n.parent_id FROM ancestors a JOIN namespaces n ON n.id=a.parent_id
        ), grants AS (
            SELECT 'group'::text AS kind,g.id FROM ancestors a JOIN groups g ON g.namespace_id=a.id
            WHERE g.deleted_at IS NULL
            UNION ALL SELECT 'project',$1::bigint WHERE $1::bigint IS NOT NULL
        ), levels AS MATERIALIZED (
            SELECT m.user_id,max(m.access_level) AS level FROM grants s
            CROSS JOIN LATERAL (SELECT user_id,access_level FROM members m
                WHERE m.source_type=s.kind AND m.source_id=s.id
                AND (m.expires_at IS NULL OR m.expires_at>now())) m
            GROUP BY m.user_id
        )
        SELECT u.id,u.username::text AS "username!",u.name,u.avatar_path,
        l.level::smallint AS "access_level!"
        FROM levels l JOIN users u ON u.id=l.user_id
        WHERE u.state='active' AND NOT u.is_bot
        AND lower(u.username::text) ~>~ coalesce($4::text,'')
        AND ($3::text IS NULL OR u.username::text ILIKE $3 OR u.name ILIKE $3)
        ORDER BY lower(u.username::text) USING ~<~ LIMIT $5"#,
        project,
        namespace_id,
        pattern,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

/// Active human members of a project including ancestor-group members, by user id after
/// `after`. `pattern` is an ILIKE pattern on username or name.
pub async fn assignable_members(
    pool: &PgPool,
    project_id: i64,
    namespace_id: i64,
    pattern: Option<&str>,
    after: i64,
    limit: i64,
) -> Result<Vec<AssignableMember>> {
    sqlx::query_as!(
        AssignableMember,
        r#"WITH RECURSIVE ancestors(id,parent_id) AS (
            SELECT id,parent_id FROM namespaces WHERE id=$2
            UNION ALL
            SELECT n.id,n.parent_id FROM ancestors a JOIN namespaces n ON n.id=a.parent_id
        ), grants AS (
            SELECT 'group'::text AS kind,g.id FROM ancestors a JOIN groups g ON g.namespace_id=a.id
            WHERE g.deleted_at IS NULL
            UNION ALL SELECT 'project',$1
        )
        SELECT u.id,u.username::text AS "username!",u.name,u.avatar_path,
        max(m.access_level)::smallint AS "access_level!"
        FROM grants s JOIN members m ON m.source_type=s.kind AND m.source_id=s.id
        JOIN users u ON u.id=m.user_id
        WHERE (m.expires_at IS NULL OR m.expires_at>now()) AND u.state='active' AND NOT u.is_bot
        AND u.id>$4 AND ($3::text IS NULL OR u.username::text ILIKE $3 OR u.name ILIKE $3)
        GROUP BY u.id ORDER BY u.id LIMIT $5"#,
        project_id,
        namespace_id,
        pattern,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

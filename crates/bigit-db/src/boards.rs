//! Issue boards: boards, their lists, the issues of a list in board order, per-list
//! counts and relative positioning.
//!
//! A board belongs to a project or a group. Its issues come from the board's project, or
//! from every project of the group and its subgroups, filtered per project by the
//! viewer's access (resolved once per query in `v`, from `group_grants` and direct
//! project memberships) and per issue by `issue_visible`'s confidentiality rule.
//!
//! Positions are shared by every project under one root namespace. Writers serialize on a
//! transaction advisory lock per root namespace ([`lock_scope`]), so concurrent moves
//! always leave a total order.
use crate::issues::Presence;
use sqlx::{PgConnection, PgPool, Result};

/// The project or group a board belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parent {
    Project(i64),
    Group(i64),
}
impl Parent {
    fn ids(self) -> (Option<i64>, Option<i64>) {
        match self {
            Self::Project(id) => (Some(id), None),
            Self::Group(id) => (None, Some(id)),
        }
    }
}

pub struct Board {
    pub id: i64,
    pub project_id: Option<i64>,
    pub group_id: Option<i64>,
    pub name: String,
    pub hide_backlog_list: bool,
    pub hide_closed_list: bool,
}

pub async fn boards(pool: &PgPool, parent: Parent, after: i64, limit: i64) -> Result<Vec<Board>> {
    let (project, group) = parent.ids();
    sqlx::query_as!(
        Board,
        "SELECT id,project_id,group_id,name,hide_backlog_list,hide_closed_list FROM boards
        WHERE (project_id=$1 OR group_id=$2) AND id>$3 ORDER BY id LIMIT $4",
        project,
        group,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

pub async fn board(pool: &PgPool, parent: Parent, id: i64) -> Result<Option<Board>> {
    let (project, group) = parent.ids();
    sqlx::query_as!(
        Board,
        "SELECT id,project_id,group_id,name,hide_backlog_list,hide_closed_list FROM boards
        WHERE id=$3 AND (project_id=$1 OR group_id=$2)",
        project,
        group,
        id
    )
    .fetch_optional(pool)
    .await
}

/// A new board with its backlog and closed lists (GitLab's defaults).
pub async fn create(pool: &PgPool, parent: Parent, name: &str) -> Result<i64> {
    let (project, group) = parent.ids();
    let mut tx = pool.begin().await?;
    let id = sqlx::query_scalar!(
        "INSERT INTO boards(project_id,group_id,name) VALUES($1,$2,$3) RETURNING id",
        project,
        group,
        name
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO board_lists(board_id,kind) VALUES($1,'backlog'),($1,'closed')",
        id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

pub async fn update(
    pool: &PgPool,
    parent: Parent,
    id: i64,
    name: Option<&str>,
    hide_backlog: Option<bool>,
    hide_closed: Option<bool>,
) -> Result<bool> {
    let (project, group) = parent.ids();
    Ok(sqlx::query!(
        "UPDATE boards SET name=coalesce($4,name),hide_backlog_list=coalesce($5,hide_backlog_list),
        hide_closed_list=coalesce($6,hide_closed_list),updated_at=now()
        WHERE id=$3 AND (project_id=$1 OR group_id=$2)",
        project,
        group,
        id,
        name,
        hide_backlog,
        hide_closed
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub async fn delete(pool: &PgPool, parent: Parent, id: i64) -> Result<bool> {
    let (project, group) = parent.ids();
    Ok(sqlx::query!(
        "DELETE FROM boards WHERE id=$3 AND (project_id=$1 OR group_id=$2)",
        project,
        group,
        id
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub struct List {
    pub id: i64,
    pub board_id: i64,
    pub kind: String,
    pub label_id: Option<i64>,
    pub position: Option<i32>,
}

/// The lists of `boards` in display order (backlog, label lists, closed).
pub async fn lists(pool: &PgPool, boards: &[i64]) -> Result<Vec<List>> {
    sqlx::query_as!(
        List,
        "SELECT id,board_id,kind,label_id,position FROM board_lists WHERE board_id=ANY($1)
        ORDER BY board_id,CASE kind WHEN 'backlog' THEN 0 WHEN 'label' THEN 1 ELSE 2 END,position,id",
        boards
    )
    .fetch_all(pool)
    .await
}

pub async fn list(pool: &PgPool, board: i64, id: i64) -> Result<Option<List>> {
    sqlx::query_as!(
        List,
        "SELECT id,board_id,kind,label_id,position FROM board_lists WHERE board_id=$1 AND id=$2",
        board,
        id
    )
    .fetch_optional(pool)
    .await
}

/// What adding a label list can fail with.
pub enum AddList {
    Added(List),
    /// The label does not exist or is outside the board's project or group hierarchy.
    UnknownLabel,
    /// The board already has a list for the label.
    Duplicate,
}

/// Append a label list. The label must belong to the board's project or one of its
/// ancestor groups (project boards), or to the group or one of its ancestors.
pub async fn add_list(pool: &PgPool, board: &Board, label: i64) -> Result<AddList> {
    let mut tx = pool.begin().await?;
    // Serialize position assignment per board.
    sqlx::query!("SELECT id FROM boards WHERE id=$1 FOR UPDATE", board.id)
        .fetch_one(&mut *tx)
        .await?;
    let allowed = sqlx::query_scalar!(
        r#"SELECT EXISTS(SELECT 1 FROM labels l WHERE l.id=$1 AND (
            ($2::bigint IS NOT NULL AND (l.project_id=$2 OR l.group_id=ANY((SELECT ancestor_group_ids(p.namespace_id)
                FROM projects p WHERE p.id=$2)::bigint[])))
            OR ($3::bigint IS NOT NULL AND l.group_id=ANY((SELECT ancestor_group_ids(g.namespace_id)
                FROM groups g WHERE g.id=$3)::bigint[])))) AS "e!""#,
        label,
        board.project_id,
        board.group_id
    )
    .fetch_one(&mut *tx)
    .await?;
    if !allowed {
        return Ok(AddList::UnknownLabel);
    }
    let added = sqlx::query_as!(
        List,
        "INSERT INTO board_lists(board_id,kind,label_id,position)
        SELECT $1,'label',$2,coalesce(max(position)+1,0) FROM board_lists WHERE board_id=$1 AND kind='label'
        ON CONFLICT (board_id,label_id) DO NOTHING
        RETURNING id,board_id,kind,label_id,position",
        board.id,
        label
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(added) = added else {
        return Ok(AddList::Duplicate);
    };
    tx.commit().await?;
    Ok(AddList::Added(added))
}

/// Move label list `id` to `position` (clamped to the last list); the others shift.
/// `None` when the list does not exist or is not a label list.
pub async fn move_list(pool: &PgPool, board: i64, id: i64, position: i32) -> Result<Option<List>> {
    let mut tx = pool.begin().await?;
    sqlx::query!("SELECT id FROM boards WHERE id=$1 FOR UPDATE", board)
        .fetch_one(&mut *tx)
        .await?;
    let Some(current) = sqlx::query_scalar!(
        "SELECT position FROM board_lists WHERE board_id=$1 AND id=$2 AND kind='label'",
        board,
        id
    )
    .fetch_optional(&mut *tx)
    .await?
    .flatten() else {
        return Ok(None);
    };
    let last = sqlx::query_scalar!(
        r#"SELECT count(*)::int-1 AS "n!" FROM board_lists WHERE board_id=$1 AND kind='label'"#,
        board
    )
    .fetch_one(&mut *tx)
    .await?;
    let target = position.clamp(0, last.max(0));
    // Park the moved list outside the range, shift the rest, then place it.
    sqlx::query!(
        "UPDATE board_lists SET position = CASE
            WHEN id=$2 THEN $4::int
            WHEN $4::int<$3::int AND position>=$4::int AND position<$3::int THEN position+1
            WHEN $4::int>$3::int AND position>$3::int AND position<=$4::int THEN position-1
            ELSE position END, updated_at=now()
        WHERE board_id=$1 AND kind='label'",
        board,
        id,
        current,
        target
    )
    .execute(&mut *tx)
    .await?;
    let list = sqlx::query_as!(
        List,
        "SELECT id,board_id,kind,label_id,position FROM board_lists WHERE id=$1",
        id
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(list))
}

/// Delete a label list and close the gap. `Ok(None)` when it does not exist,
/// `Ok(Some(false))` when it is a backlog or closed list (those are hidden instead).
pub async fn delete_list(pool: &PgPool, board: i64, id: i64) -> Result<Option<bool>> {
    let mut tx = pool.begin().await?;
    sqlx::query!("SELECT id FROM boards WHERE id=$1 FOR UPDATE", board)
        .fetch_one(&mut *tx)
        .await?;
    let Some(row) = sqlx::query!(
        "SELECT kind,position FROM board_lists WHERE board_id=$1 AND id=$2",
        board,
        id
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    let Some(position) = row.position.filter(|_| row.kind == "label") else {
        return Ok(Some(false));
    };
    sqlx::query!("DELETE FROM board_lists WHERE id=$1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!(
        "UPDATE board_lists SET position=position-1,updated_at=now()
        WHERE board_id=$1 AND kind='label' AND position>$2",
        board,
        position
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(true))
}

/// Filters of a board (the issue list's filters without state and ordering).
pub struct Filter<'a> {
    pub viewer: i64,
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

/// The issues a board reads: one project, or the projects of a group's namespace tree.
#[derive(Clone, Copy)]
pub struct Scope {
    pub project_id: Option<i64>,
    pub group_namespace_id: Option<i64>,
}

/// Which list's issues to read.
pub struct ListSpec {
    pub board_id: i64,
    pub kind: String,
    pub label_id: Option<i64>,
}

/// Keyset cursor in board order: `(relative_position, id)` of the last row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct After {
    pub position: Option<i64>,
    pub id: i64,
}

pub struct BoardIssue {
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
    pub title: String,
    pub state: String,
    pub confidential: bool,
    pub milestone_id: Option<i64>,
    pub due_date: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub relative_position: Option<i64>,
}

// The readable projects of the scope (`r`) and the filtered, visible issues of each.
// `$select` reads `i`; `$inner` continues the per-project WHERE; `$outer` follows the
// LATERAL join. SQL stays a literal.
macro_rules! scoped {
    ($ty:ident, $select:literal, $inner:literal, $outer:literal, $s:expr, $f:expr $(, $arg:expr)*) => {
        sqlx::query_as!(
            $ty,
            r#"WITH RECURSIVE tree(id) AS (
                SELECT $1::bigint WHERE $1::bigint IS NOT NULL
                UNION ALL
                SELECT n.id FROM tree t JOIN namespaces n ON n.parent_id=t.id
                JOIN groups g ON g.namespace_id=n.id AND g.deleted_at IS NULL
            ), gg AS MATERIALIZED (
                SELECT namespace_id,level FROM group_grants($2)
            ), v AS MATERIALIZED (
                SELECT p.id,p.namespace_id,p.visibility,greatest(
                    coalesce((SELECT max(gg.level) FROM gg WHERE gg.namespace_id=p.namespace_id),0),
                    coalesce((SELECT max(m.access_level) FROM members m WHERE m.source_type='project'
                        AND m.source_id=p.id AND m.user_id=$2 AND (m.expires_at IS NULL OR m.expires_at>now())),0)
                ) AS level
                FROM projects p WHERE p.deleted_at IS NULL AND p.issues_enabled
                AND (p.id=$3 OR p.namespace_id IN (SELECT id FROM tree))
            ), r AS MATERIALIZED (
                SELECT id,namespace_id,level FROM v WHERE level>=10 OR visibility='internal'
            )
            "# + $select + r#"
            FROM r CROSS JOIN LATERAL (
                SELECT i.* FROM issues i WHERE i.project_id=r.id
                AND (NOT i.confidential OR r.level>=20 OR i.author_id=$2
                     OR EXISTS(SELECT 1 FROM issue_assignees a WHERE a.issue_id=i.id AND a.user_id=$2))
                AND ($4::bool IS NULL OR i.confidential=$4)
                AND ($5::bigint IS NULL OR i.author_id=$5)
                AND ($6::text IS NULL OR ($6='none') <> EXISTS(SELECT 1 FROM issue_assignees a WHERE a.issue_id=i.id))
                AND ($7::bigint IS NULL OR EXISTS(SELECT 1 FROM issue_assignees a WHERE a.issue_id=i.id AND a.user_id=$7))
                AND (cardinality($8::text[])=0 OR i.id IN (SELECT ll.target_id FROM labels l
                     JOIN labels_links ll ON ll.label_id=l.id AND ll.target_type='issue'
                     WHERE l.title=ANY($8)
                       AND (l.project_id=r.id OR l.group_id=ANY((SELECT ancestor_group_ids(r.namespace_id))::bigint[]))
                     GROUP BY ll.target_id HAVING count(DISTINCT l.title)=cardinality($8::text[])))
                AND ($9::text IS NULL OR ($9='none') <> EXISTS(SELECT 1 FROM labels_links ll
                     WHERE ll.target_type='issue' AND ll.target_id=i.id))
                AND ($10::text IS NULL OR ($10='none')=(i.milestone_id IS NULL))
                AND ($11::text IS NULL OR i.milestone_id IN (SELECT m.id FROM milestones m WHERE m.title=$11
                     AND (m.project_id=r.id OR m.group_id=ANY((SELECT ancestor_group_ids(r.namespace_id))::bigint[]))))
                AND ($12::text IS NULL OR i.title ILIKE $12 OR i.description_md ILIKE $12) "#
                + $inner + ") i " + $outer,
            $s.group_namespace_id,
            $f.viewer,
            $s.project_id,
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

/// One page of a list's issues in board order: `relative_position` ascending (unplaced
/// issues last), then newest first. Each readable project contributes at most one page
/// through `issue_board_order`, and the pages are merged.
pub async fn list_issues(
    pool: &PgPool,
    scope: Scope,
    f: &Filter<'_>,
    list: &ListSpec,
    after: Option<After>,
    limit: i64,
) -> Result<Vec<BoardIssue>> {
    let state = if list.kind == "closed" {
        "closed"
    } else {
        "opened"
    };
    let (has_cursor, position, id) = match after {
        Some(a) => (true, a.position, a.id),
        None => (false, None, 0),
    };
    scoped!(
        BoardIssue,
        r#"SELECT i.id AS "id!",i.iid AS "iid!",i.project_id AS "project_id!",i.title AS "title!",
        i.state AS "state!",i.confidential AS "confidential!",i.milestone_id,
        to_char(i.due_date,'YYYY-MM-DD') AS due_date,
        to_char(i.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(i.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
        i.relative_position"#,
        r#"AND i.state=$13
        AND ($14::text<>'label' OR EXISTS(SELECT 1 FROM labels_links ll
             WHERE ll.target_type='issue' AND ll.target_id=i.id AND ll.label_id=$15))
        AND ($14::text<>'backlog' OR NOT EXISTS(SELECT 1 FROM labels_links ll
             JOIN board_lists bl ON bl.label_id=ll.label_id AND bl.board_id=$16
             WHERE ll.target_type='issue' AND ll.target_id=i.id))
        AND (NOT $17::bool OR CASE WHEN $18::bigint IS NULL THEN i.relative_position IS NULL AND i.id<$19
             ELSE i.relative_position>$18 OR (i.relative_position=$18 AND i.id<$19) OR i.relative_position IS NULL END)
        ORDER BY i.relative_position ASC NULLS LAST,i.id DESC LIMIT $20"#,
        "ORDER BY i.relative_position ASC NULLS LAST,i.id DESC LIMIT $20",
        scope,
        f,
        state,
        list.kind,
        list.label_id,
        list.board_id,
        has_cursor,
        position,
        id,
        limit
    )
    .fetch_all(pool)
    .await
}

pub struct ListCount {
    pub id: i64,
    pub count: i64,
}

/// Matching readable issues per list of `boards` (all in `scope`), in one query.
pub async fn counts(
    pool: &PgPool,
    scope: Scope,
    f: &Filter<'_>,
    boards: &[i64],
) -> Result<Vec<ListCount>> {
    scoped!(
        ListCount,
        r#", vi AS MATERIALIZED (SELECT i.id,i.state"#,
        "",
        r#") SELECT bl.id AS "id!",(CASE bl.kind
            WHEN 'closed' THEN (SELECT count(*) FROM vi WHERE vi.state='closed')
            WHEN 'label' THEN (SELECT count(*) FROM vi JOIN labels_links ll ON ll.target_type='issue'
                AND ll.target_id=vi.id AND ll.label_id=bl.label_id WHERE vi.state='opened')
            ELSE (SELECT count(*) FROM vi WHERE vi.state='opened' AND NOT EXISTS(
                SELECT 1 FROM labels_links ll JOIN board_lists o ON o.label_id=ll.label_id AND o.board_id=bl.board_id
                WHERE ll.target_type='issue' AND ll.target_id=vi.id)) END) AS "count!"
        FROM board_lists bl WHERE bl.board_id=ANY($13)"#,
        scope,
        f,
        boards
    )
    .fetch_all(pool)
    .await
}

/// Label titles of a set of labels.
pub struct LabelRow {
    pub id: i64,
    pub title: String,
    pub color: String,
    pub description: String,
    pub project_id: Option<i64>,
    pub group_id: Option<i64>,
}

pub async fn labels(pool: &PgPool, ids: &[i64]) -> Result<Vec<LabelRow>> {
    sqlx::query_as!(
        LabelRow,
        "SELECT id,title,color,description,project_id,group_id FROM labels WHERE id=ANY($1)",
        ids
    )
    .fetch_all(pool)
    .await
}

/// A board that issue `project` may be moved on: the project's own board or a board of
/// one of its ancestor groups.
pub async fn board_for_project(pool: &PgPool, project: i64, id: i64) -> Result<Option<Board>> {
    sqlx::query_as!(
        Board,
        "SELECT b.id,b.project_id,b.group_id,b.name,b.hide_backlog_list,b.hide_closed_list
        FROM boards b WHERE b.id=$2 AND (b.project_id=$1 OR b.group_id=ANY((SELECT ancestor_group_ids(p.namespace_id)
            FROM projects p WHERE p.id=$1)::bigint[]))",
        project,
        id
    )
    .fetch_optional(pool)
    .await
}

// ---------------------------------------------------------------------------------------
// Relative positioning (GitLab's RelativePositioning, simplified): sparse integers with
// gaps of `GAP`; a move takes the midpoint between its neighbours and renumbers the whole
// scope when there is no integer left between them.

/// Distance between positions after placing at an end or rebalancing.
pub const GAP: i64 = 1024;

/// Serialize position changes for the root namespace of `project` until the transaction
/// ends; returns the scope's project ids.
pub async fn lock_scope(tx: &mut PgConnection, project: i64) -> Result<Vec<i64>> {
    let root = sqlx::query_scalar!(
        r#"SELECT root_namespace_id(namespace_id) AS "root!" FROM projects WHERE id=$1"#,
        project
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('issue_position:' || $1::bigint, 0))",
        root
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query_scalar!(r#"SELECT namespace_tree_project_ids($1) AS "ids!""#, root)
        .fetch_one(&mut *tx)
        .await
}

/// The issues among `ids` that are in the scope and that `viewer` can read.
pub async fn visible_neighbours(
    tx: &mut PgConnection,
    scope: &[i64],
    ids: &[i64],
    viewer: i64,
) -> Result<Vec<i64>> {
    sqlx::query_scalar!(
        "SELECT id FROM issues WHERE id=ANY($2) AND project_id=ANY($1) AND issue_visible($3,id)",
        scope,
        ids,
        viewer
    )
    .fetch_all(&mut *tx)
    .await
}

/// One issue as a board card row.
pub async fn card(pool: &PgPool, id: i64) -> Result<BoardIssue> {
    sqlx::query_as!(
        BoardIssue,
        r#"SELECT i.id,i.iid,i.project_id,i.title,i.state,i.confidential,i.milestone_id,
        to_char(i.due_date,'YYYY-MM-DD') AS due_date,
        to_char(i.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(i.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
        i.relative_position FROM issues i WHERE i.id=$1"#,
        id
    )
    .fetch_one(pool)
    .await
}

/// Give every unplaced issue of the scope (except `moved`) a position after the last
/// placed one, newest first, which keeps the displayed order.
async fn place_unplaced(tx: &mut PgConnection, scope: &[i64], moved: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE issues i SET relative_position=m.top+$3*s.rn FROM
            (SELECT id,row_number() OVER (ORDER BY id DESC) AS rn FROM issues
             WHERE project_id=ANY($1) AND relative_position IS NULL AND id<>$2) s,
            (SELECT coalesce(max(relative_position),0) AS top FROM issues
             WHERE project_id=ANY($1) AND relative_position IS NOT NULL) m
        WHERE i.id=s.id",
        scope,
        moved,
        GAP
    )
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Renumber every placed issue of the scope (except `moved`) with even gaps, keeping
/// the order.
pub async fn rebalance(tx: &mut PgConnection, scope: &[i64], moved: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE issues i SET relative_position=$3*s.rn FROM
            (SELECT id,row_number() OVER (ORDER BY relative_position,id DESC) AS rn FROM issues
             WHERE project_id=ANY($1) AND relative_position IS NOT NULL AND id<>$2) s
        WHERE i.id=s.id AND i.relative_position IS DISTINCT FROM $3*s.rn",
        scope,
        moved,
        GAP
    )
    .execute(&mut *tx)
    .await?;
    Ok(())
}

async fn position_of(tx: &mut PgConnection, id: i64) -> Result<Option<i64>> {
    sqlx::query_scalar!("SELECT relative_position FROM issues WHERE id=$1", id)
        .fetch_one(&mut *tx)
        .await
}

/// The nearest placed position strictly after (`next`) or before `from` in the scope.
async fn adjacent(
    tx: &mut PgConnection,
    scope: &[i64],
    moved: i64,
    from: i64,
    next: bool,
) -> Result<Option<i64>> {
    sqlx::query_scalar!(
        "SELECT CASE WHEN $4 THEN min(relative_position) FILTER (WHERE relative_position>$3)
                     ELSE max(relative_position) FILTER (WHERE relative_position<$3) END
        FROM issues WHERE project_id=ANY($1) AND relative_position IS NOT NULL AND id<>$2",
        scope,
        moved,
        from,
        next
    )
    .fetch_one(&mut *tx)
    .await
}

/// Why a placement failed.
#[derive(Debug, PartialEq, Eq)]
pub enum Placement {
    Placed(i64),
    /// `before` is not above `after` in the current order.
    OutOfOrder,
}

/// Place `moved` directly below `before` and directly above `after` (either may be
/// absent, not both). Call with the scope lock held ([`lock_scope`]).
pub async fn place(
    tx: &mut PgConnection,
    scope: &[i64],
    moved: i64,
    before: Option<i64>,
    after: Option<i64>,
) -> Result<Placement> {
    for _ in 0..2 {
        let mut b = match before {
            Some(id) => position_of(tx, id).await?,
            None => None,
        };
        let mut a = match after {
            Some(id) => position_of(tx, id).await?,
            None => None,
        };
        if (before.is_some() && b.is_none()) || (after.is_some() && a.is_none()) {
            place_unplaced(tx, scope, moved).await?;
            b = match before {
                Some(id) => position_of(tx, id).await?,
                None => None,
            };
            a = match after {
                Some(id) => position_of(tx, id).await?,
                None => None,
            };
        }
        let (low, high) = match (b, a) {
            (Some(b), Some(a)) => (Some(b), Some(a)),
            (Some(b), None) => (Some(b), adjacent(tx, scope, moved, b, true).await?),
            (None, Some(a)) => (adjacent(tx, scope, moved, a, false).await?, Some(a)),
            (None, None) => return Ok(Placement::OutOfOrder),
        };
        let target = match (low, high) {
            (Some(l), Some(h)) if l >= h => return Ok(Placement::OutOfOrder),
            (Some(l), Some(h)) if h - l >= 2 => Some(l + (h - l) / 2),
            (Some(l), None) => l.checked_add(GAP).filter(|p| *p < i64::MAX / 2),
            (None, Some(h)) => h.checked_sub(GAP).filter(|p| *p > i64::MIN / 2),
            _ => None,
        };
        if let Some(position) = target {
            sqlx::query!(
                "UPDATE issues SET relative_position=$2 WHERE id=$1",
                moved,
                position
            )
            .execute(&mut *tx)
            .await?;
            return Ok(Placement::Placed(position));
        }
        // No room between the neighbours (or at an extreme): renumber and retry once.
        rebalance(tx, scope, moved).await?;
    }
    Ok(Placement::OutOfOrder)
}

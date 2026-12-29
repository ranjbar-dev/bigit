//! User profiles: who a person is, and as much of their work as the viewer may see.
//! Every query filters by the viewer (`readable_projects`, and the confidential-issue rule
//! of `issue_visible`), so a profile never shows that something hidden exists.
use serde_json::Value;
use sqlx::{PgPool, Result};

pub struct Person {
    pub id: i64,
    pub username: String,
    pub name: String,
    pub avatar_path: Option<String>,
    pub is_bot: bool,
    /// `active` or `blocked`.
    pub state: String,
    pub created_at: String,
}

/// An account with a profile: not a pending invitation, not the ghost.
pub async fn person(pool: &PgPool, username: &str) -> Result<Option<Person>> {
    sqlx::query_as!(
        Person,
        r#"SELECT id,username::text AS "username!",name,avatar_path,is_bot,state,
        to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
        FROM users WHERE username=$1::text::citext AND state IN ('active','blocked') AND NOT is_ghost"#,
        username
    )
    .fetch_optional(pool)
    .await
}

/// `$head` over the activity of person `$2` that viewer `$1` can read, then `$tail`.
/// Registry pushes are left out, as are comments that were deleted.
macro_rules! activity {
    ($kind:ident!($($ty:ty,)? $head:literal, $tail:literal $(, $arg:expr)*)) => {
        sqlx::$kind!(
            $($ty,)?
            $head + r#" FROM events e
            JOIN readable_projects($1) r ON r.project_id=e.project_id
            JOIN projects p ON p.id=e.project_id
            WHERE e.actor_id=$2 AND CASE e.target_type
                WHEN 'project' THEN e.action='push' AND r.level>=20
                WHEN 'merge_request' THEN p.mrs_enabled AND r.level>=20
                WHEN 'issue' THEN p.issues_enabled AND EXISTS(SELECT 1 FROM issues i
                    WHERE i.id=e.target_id AND (NOT i.confidential OR issue_visible($1,i.id)))
                WHEN 'note' THEN EXISTS(SELECT 1 FROM notes n WHERE n.id=e.target_id)
                    AND CASE e.data->>'noteable_type'
                        WHEN 'merge_request' THEN p.mrs_enabled AND r.level>=20
                        ELSE p.issues_enabled AND EXISTS(SELECT 1 FROM issues i
                            WHERE i.project_id=e.project_id AND i.iid=(e.data->>'iid')::bigint
                            AND (NOT i.confidential OR issue_visible($1,i.id))) END
                ELSE false END "# + $tail
            $(, $arg)*
        )
    };
}

pub struct Event {
    pub id: i64,
    pub action: String,
    /// `project` (a push), `issue`, `merge_request` or `note`.
    pub target_type: String,
    pub target_id: Option<i64>,
    pub created_at: String,
    pub project_id: i64,
    pub project_name: String,
    pub project_path: String,
    /// `issue` or `merge_request`, for a comment.
    pub noteable_type: Option<String>,
    pub iid: Option<i64>,
    pub title: Option<String>,
    /// The first refs of a push: `[{old_sha, new_sha, ref_name}]`.
    pub updates: Value,
}

/// The person's activity before event `before` (0: from the newest), newest first.
pub async fn events(
    pool: &PgPool,
    viewer: i64,
    person: i64,
    before: i64,
    limit: i64,
) -> Result<Vec<Event>> {
    activity!(query_as!(
        Event,
        r#"SELECT e.id,e.action,e.target_type,e.target_id,
            to_char(e.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
            p.id AS project_id,p.name AS project_name,p.full_path::text AS "project_path!",
            e.data->>'noteable_type' AS noteable_type,(e.data->>'iid')::bigint AS iid,
            CASE WHEN e.target_type='project' THEN NULL
                WHEN 'merge_request' IN (e.target_type,e.data->>'noteable_type') THEN
                    (SELECT m.title FROM merge_requests m WHERE m.project_id=e.project_id AND m.iid=(e.data->>'iid')::bigint)
                ELSE (SELECT i.title FROM issues i WHERE i.project_id=e.project_id AND i.iid=(e.data->>'iid')::bigint)
            END AS title,
            jsonb_path_query_array(e.data,'$.updates[0 to 2]') AS "updates!""#,
        "AND ($3::bigint=0 OR e.id<$3) ORDER BY e.id DESC LIMIT $4",
        viewer,
        person,
        before,
        limit
    ))
    .fetch_all(pool)
    .await
}

pub struct Day {
    pub day: String,
    pub count: i64,
}

/// Contributions per day (UTC) of the last year, days without any left out.
pub async fn calendar(pool: &PgPool, viewer: i64, person: i64) -> Result<Vec<Day>> {
    activity!(query_as!(
        Day,
        r#"SELECT to_char(e.created_at AT TIME ZONE 'UTC','YYYY-MM-DD') AS "day!",count(*) AS "count!""#,
        "AND e.created_at>=(date_trunc('day',now() AT TIME ZONE 'UTC')-interval '1 year') AT TIME ZONE 'UTC'
        GROUP BY 1 ORDER BY 1",
        viewer,
        person
    ))
    .fetch_all(pool)
    .await
}

/// The projects the person contributed to in the last year.
pub async fn contributed(pool: &PgPool, viewer: i64, person: i64) -> Result<Vec<i64>> {
    activity!(query_scalar!(
        r#"SELECT DISTINCT e.project_id AS "id!""#,
        "AND e.created_at>=now()-interval '1 year'",
        viewer,
        person
    ))
    .fetch_all(pool)
    .await
}

/// The groups the person is a direct member of (not filtered by viewer).
pub async fn groups(pool: &PgPool, person: i64) -> Result<Vec<i64>> {
    sqlx::query_scalar!(
        "SELECT source_id FROM members WHERE user_id=$1 AND source_type='group'
        AND (expires_at IS NULL OR expires_at>now())",
        person
    )
    .fetch_all(pool)
    .await
}

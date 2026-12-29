use sqlx::{PgPool, Postgres, Result, Transaction};
pub mod avatars;
pub mod children;
pub mod groups;
pub mod lifecycle;
/// Facts of a project that its repository page shows.
pub struct ProjectFacts {
    pub ci_config_path: String,
    pub created_at: String,
}

pub async fn project_facts(pool: &PgPool, id: i64) -> Result<Option<ProjectFacts>> {
    sqlx::query_as!(
        ProjectFacts,
        r#"SELECT ci_config_path,
            to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
        FROM projects WHERE id=$1 AND deleted_at IS NULL"#,
        id
    )
    .fetch_optional(pool)
    .await
}

#[cfg(test)]
mod tests;

pub struct Group {
    pub require_2fa: bool,
    pub grace_days: i32,
    pub id: i64,
    pub namespace_id: i64,
    pub name: String,
    pub full_path: String,
    pub parent_id: Option<i64>,
    pub depth: i16,
    pub level: i16,
    pub description: String,
    pub visibility: String,
    /// `/-/avatars/group/<id>?v=<version>`, when the group has an avatar.
    pub avatar_path: Option<String>,
    /// The viewer has no role in the group (`level` 0) but may see it in a limited way,
    /// because they are a direct member of a project or group inside it (`member_paths`;
    /// docs/SECURITY.md "Limited group visibility"). Never set together with a role.
    pub limited: bool,
}
pub struct Project {
    pub default_branch: String,
    pub archived: bool,
    pub id: i64,
    pub namespace_id: i64,
    pub name: String,
    pub full_path: String,
    pub visibility: String,
    /// The project description (plain text, may be empty).
    pub description: String,
    pub level: i16,
    /// Merge request settings (Settings > Merge requests).
    pub merge_method: String,
    pub squash_option: String,
    pub only_merge_if_threads_resolved: bool,
    pub reset_approvals_on_push: bool,
    pub remove_source_branch_default: bool,
    /// "Pipelines must succeed" (GitLab `only_allow_merge_if_pipeline_succeeds`).
    pub only_merge_if_pipeline_succeeds: bool,
    /// "Skipped pipelines are considered successful".
    pub allow_merge_on_skipped_pipeline: bool,
    /// Project features (Settings > General > Visibility, project features).
    pub wiki_enabled: bool,
    pub snippets_enabled: bool,
    /// `/-/avatars/project/<id>?v=<version>`, when the project has an avatar.
    pub avatar_path: Option<String>,
}

/// The project settings a Maintainer can change (merge requests, wiki and snippet
/// features); `None` keeps the current value.
#[derive(Default, Clone)]
pub struct MergeSettings {
    pub merge_method: Option<String>,
    pub squash_option: Option<String>,
    pub only_merge_if_threads_resolved: Option<bool>,
    pub reset_approvals_on_push: Option<bool>,
    pub remove_source_branch_default: Option<bool>,
    pub only_merge_if_pipeline_succeeds: Option<bool>,
    pub allow_merge_on_skipped_pipeline: Option<bool>,
    pub wiki_enabled: Option<bool>,
    pub snippets_enabled: Option<bool>,
}
impl MergeSettings {
    pub fn is_empty(&self) -> bool {
        self.merge_method.is_none()
            && self.squash_option.is_none()
            && self.only_merge_if_threads_resolved.is_none()
            && self.reset_approvals_on_push.is_none()
            && self.remove_source_branch_default.is_none()
            && self.only_merge_if_pipeline_succeeds.is_none()
            && self.allow_merge_on_skipped_pipeline.is_none()
            && !self.has_features()
    }
    /// Whether a project feature (wiki, snippets) changes.
    pub fn has_features(&self) -> bool {
        self.wiki_enabled.is_some() || self.snippets_enabled.is_some()
    }
}
pub struct Member {
    pub user_id: i64,
    pub username: String,
    pub name: String,
    pub avatar_path: Option<String>,
    pub is_bot: bool,
    pub access_level: i16,
}
pub fn is_conflict(e: &sqlx::Error) -> bool {
    e.as_database_error()
        .is_some_and(|e| e.is_unique_violation())
}

/// The groups the viewer has a role on, and (with `limited`) every other group on the way to
/// a project or group they are a direct member of (`member_paths`).
pub async fn groups(
    pool: &PgPool,
    viewer: i64,
    after: i64,
    limit: i64,
    ids: Option<&[i64]>,
) -> Result<Vec<Group>> {
    sqlx::query_as!(Group,r#"WITH granted AS MATERIALIZED (SELECT group_id,level FROM group_grants($1)),
        above AS MATERIALIZED (
            SELECT DISTINCT array_to_string(s.parts[1:k],'/')::citext AS path
            FROM (SELECT string_to_array(m.path,'/') AS parts FROM member_paths($1) m) s
            CROSS JOIN LATERAL generate_series(1,cardinality(s.parts)-1) k
        ), visible AS (
            SELECT group_id,level,false AS limited FROM granted
            UNION ALL
            SELECT g.id,0::smallint,true FROM above a JOIN namespaces n ON n.full_path=a.path
            JOIN groups g ON g.namespace_id=n.id AND g.deleted_at IS NULL
            WHERE NOT EXISTS (SELECT 1 FROM granted r WHERE r.group_id=g.id)
        )
        SELECT g.id,g.require_2fa,g.two_factor_grace_days as grace_days,g.namespace_id,g.name,n.full_path::text as "full_path!",parent.id as "parent_id?",n.depth,v.level as "level!",g.description,g.visibility,g.avatar_path,v.limited AS "limited!"
        FROM visible v JOIN groups g ON g.id=v.group_id
        JOIN namespaces n ON n.id=g.namespace_id LEFT JOIN groups parent ON parent.namespace_id=n.parent_id
        WHERE g.id>$2 AND ($4::bigint[] IS NULL OR g.id=ANY($4))
        ORDER BY g.id LIMIT $3"#,viewer,after,limit,ids).fetch_all(pool).await
}
/// What [`projects`] leaves out of the projects a viewer can read.
#[derive(Default, Clone, Copy)]
pub struct ProjectFilter<'a> {
    /// Only these projects.
    pub ids: Option<&'a [i64]>,
    /// Only projects the viewer has a role on (not internal ones of others).
    pub member: bool,
    pub archived: Option<bool>,
    /// An ILIKE pattern on the name or full path.
    pub pattern: Option<&'a str>,
}

/// The projects the viewer can read, by id after `after`.
pub async fn projects(
    pool: &PgPool,
    viewer: i64,
    after: i64,
    limit: i64,
    filter: &ProjectFilter<'_>,
) -> Result<Vec<Project>> {
    sqlx::query_as!(Project,r#"WITH visible AS (
      (SELECT p.id,g.level FROM group_grants($1) g
        CROSS JOIN LATERAL (SELECT id FROM projects
          WHERE namespace_id=g.namespace_id AND id>$2 AND deleted_at IS NULL
          AND ($4::bigint[] IS NULL OR id=ANY($4))
          AND ($6::boolean IS NULL OR (archived_at IS NOT NULL)=$6)
          AND ($7::text IS NULL OR name ILIKE $7 OR full_path::text ILIKE $7)
          ORDER BY id LIMIT $3) p
        ORDER BY p.id LIMIT $3)
      UNION ALL
      (SELECT m.source_id,m.access_level FROM members m JOIN projects p ON m.source_id=p.id
        WHERE m.user_id=$1 AND m.source_type='project' AND m.source_id>$2 AND p.deleted_at IS NULL
        AND ($4 IS NULL OR m.source_id=ANY($4))
        AND ($6 IS NULL OR (p.archived_at IS NOT NULL)=$6)
        AND ($7 IS NULL OR p.name ILIKE $7 OR p.full_path::text ILIKE $7)
        AND (m.expires_at IS NULL OR m.expires_at>now()) ORDER BY m.source_id LIMIT $3)
      UNION ALL
      (SELECT id,0::smallint FROM projects WHERE id>$2 AND deleted_at IS NULL AND visibility='internal'
        AND NOT $5 AND ($4 IS NULL OR id=ANY($4))
        AND ($6 IS NULL OR (archived_at IS NOT NULL)=$6)
        AND ($7 IS NULL OR name ILIKE $7 OR full_path::text ILIKE $7) ORDER BY id LIMIT $3)
    )
    SELECT p.id,p.namespace_id,p.name,p.full_path::text as "full_path!",p.visibility,p.default_branch,(p.archived_at IS NOT NULL) as "archived!",max(v.level) as "level!",
    p.merge_method,p.squash_option,p.only_merge_if_threads_resolved,p.reset_approvals_on_push,p.remove_source_branch_default,
    p.only_merge_if_pipeline_succeeds,p.allow_merge_on_skipped_pipeline,p.wiki_enabled,p.snippets_enabled,p.description,p.avatar_path
    FROM visible v JOIN projects p ON p.id=v.id WHERE p.deleted_at IS NULL
    GROUP BY p.id ORDER BY p.id LIMIT $3"#,viewer,after,limit,filter.ids,filter.member,filter.archived,filter.pattern).fetch_all(pool).await
}

/// How many projects each tab of the project list holds.
pub struct ProjectCounts {
    pub all: i64,
    pub personal: i64,
    pub member: i64,
    pub inactive: i64,
}

pub async fn project_counts(pool: &PgPool, viewer: i64) -> Result<ProjectCounts> {
    sqlx::query_as!(
        ProjectCounts,
        r#"SELECT count(*) AS "all!",
            count(*) FILTER (WHERE p.archived_at IS NULL AND n.kind='user' AND n.owner_user_id=$1) AS "personal!",
            count(*) FILTER (WHERE p.archived_at IS NULL AND r.member) AS "member!",
            count(*) FILTER (WHERE p.archived_at IS NOT NULL AND r.member) AS "inactive!"
        FROM readable_projects($1) r JOIN projects p ON p.id=r.project_id
        JOIN namespaces n ON n.id=p.namespace_id"#,
        viewer
    )
    .fetch_one(pool)
    .await
}

/// The projects in the person's own namespace (not filtered by viewer).
pub async fn personal_projects(pool: &PgPool, person: i64) -> Result<Vec<i64>> {
    sqlx::query_scalar!(
        "SELECT p.id FROM namespaces n JOIN projects p ON p.namespace_id=n.id
        WHERE n.kind='user' AND n.owner_user_id=$1 AND p.deleted_at IS NULL",
        person
    )
    .fetch_all(pool)
    .await
}

/// Where a project is created: a group, or a person's own namespace.
pub struct Parent {
    pub namespace_id: i64,
    pub full_path: String,
}
impl From<Group> for Parent {
    fn from(group: Group) -> Self {
        Self {
            namespace_id: group.namespace_id,
            full_path: group.full_path,
        }
    }
}

/// The person's own namespace (`/<username>`), where only they create projects.
pub async fn personal_namespace(pool: &PgPool, person: i64) -> Result<Option<Parent>> {
    sqlx::query_as!(
        Parent,
        r#"SELECT id AS namespace_id,full_path::text AS "full_path!" FROM namespaces
        WHERE kind='user' AND owner_user_id=$1"#,
        person
    )
    .fetch_optional(pool)
    .await
}

/// One member shown on a project or group list row (`total` counts them all).
pub struct MemberPreview {
    pub source_id: i64,
    pub total: i64,
    pub user_id: i64,
    pub username: String,
    pub name: String,
    pub avatar_path: Option<String>,
    pub is_bot: bool,
}

/// The people with access to each listed project or group, direct and inherited
/// from parent groups, highest role first: at most `per` each, one query per page.
/// Bots and inactive accounts are left out.
pub async fn members_preview(
    pool: &PgPool,
    kind: &str,
    ids: &[i64],
    per: i64,
) -> Result<Vec<MemberPreview>> {
    sqlx::query_as!(
        MemberPreview,
        r#"WITH RECURSIVE base(oid,nid) AS (
            SELECT p.id,p.namespace_id FROM projects p WHERE $1='project' AND p.id=ANY($2)
            UNION ALL
            SELECT g.id,g.namespace_id FROM groups g WHERE $1='group' AND g.id=ANY($2)
        ), anc(oid,nid,depth) AS (
            SELECT oid,nid,0 FROM base
            UNION ALL
            SELECT a.oid,n.parent_id,a.depth+1 FROM anc a JOIN namespaces n ON n.id=a.nid
            WHERE n.parent_id IS NOT NULL AND a.depth<20
        ), src(oid,kind,sid) AS (
            SELECT a.oid,'group',g.id FROM anc a
            JOIN groups g ON g.namespace_id=a.nid AND g.deleted_at IS NULL
            UNION ALL
            SELECT oid,'project',oid FROM base WHERE $1='project'
        ), eff AS (
            SELECT s.oid,m.user_id,max(m.access_level) AS level FROM src s
            JOIN members m ON m.source_type=s.kind AND m.source_id=s.sid
            JOIN users u ON u.id=m.user_id AND u.state='active' AND NOT u.is_bot
            WHERE m.expires_at IS NULL OR m.expires_at>now()
            GROUP BY s.oid,m.user_id
        ), ranked AS (
            SELECT oid,user_id,
                row_number() OVER (PARTITION BY oid ORDER BY level DESC,user_id) AS rn,
                count(*) OVER (PARTITION BY oid) AS total
            FROM eff
        )
        SELECT r.oid AS "source_id!",r.total AS "total!",u.id AS user_id,
            u.username::text AS "username!",u.name,u.avatar_path,u.is_bot
        FROM ranked r JOIN users u ON u.id=r.user_id
        WHERE r.rn<=$3 ORDER BY r.oid,r.rn"#,
        kind,
        ids,
        per
    )
    .fetch_all(pool)
    .await
}

pub enum Lookup<'a> {
    Id(i64),
    Path(&'a str),
    Namespace(i64),
}
impl<'a> Lookup<'a> {
    fn parts(&self) -> (Option<i64>, Option<&'a str>, Option<i64>) {
        match self {
            Self::Id(id) => (Some(*id), None, None),
            Self::Path(path) => (None, Some(*path), None),
            Self::Namespace(ns) => (None, None, Some(*ns)),
        }
    }
}
pub async fn group(pool: &PgPool, viewer: i64, key: Lookup<'_>) -> Result<Option<Group>> {
    let (id, path, ns) = key.parts();
    // `limited` holds only without a role (Rust clears it otherwise), so the SQL returns
    // the raw test: a strict path prefix of one of the viewer's direct memberships (the
    // same ancestry test as group transfer and delete). Both expressions sit in the select
    // list, so they run for the matching row only.
    let row = sqlx::query_as!(Group,r#"SELECT g.id,g.require_2fa,g.two_factor_grace_days as grace_days,g.namespace_id,g.name,n.full_path::text as "full_path!",parent.id as "parent_id?",n.depth,
        effective_level($1,n.id,NULL) as "level!",g.description,g.visibility,g.avatar_path,
        EXISTS(SELECT 1 FROM member_paths($1) m
            WHERE left(m.path,length(n.full_path::text)+1)=n.full_path::text||'/') AS "limited!"
        FROM groups g JOIN namespaces n ON g.namespace_id=n.id
        LEFT JOIN groups parent ON parent.namespace_id=n.parent_id
        WHERE g.deleted_at IS NULL AND (g.id=$2 OR n.full_path=$3::text::citext OR n.id=$4)"#,viewer,id,path,ns).fetch_optional(pool).await?;
    Ok(row.map(|g| Group {
        limited: g.limited && g.level < 10,
        ..g
    }))
}
pub async fn project(pool: &PgPool, viewer: i64, key: Lookup<'_>) -> Result<Option<Project>> {
    let (id, path, _) = key.parts();
    sqlx::query_as!(Project,r#"SELECT id,namespace_id,name,full_path::text as "full_path!",visibility,default_branch,(archived_at IS NOT NULL) AS "archived!",
        effective_level($1,namespace_id,id) as "level!",
        merge_method,squash_option,only_merge_if_threads_resolved,reset_approvals_on_push,remove_source_branch_default,
        only_merge_if_pipeline_succeeds,allow_merge_on_skipped_pipeline,wiki_enabled,snippets_enabled,description,avatar_path
        FROM projects WHERE deleted_at IS NULL AND (id=$2 OR full_path=$3::text::citext)"#,viewer,id,path).fetch_optional(pool).await
}

async fn created(
    tx: &mut Transaction<'_, Postgres>,
    viewer: i64,
    kind: &str,
    id: i64,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO members(user_id,source_type,source_id,access_level) VALUES($1,$2,$3,50)",
        viewer,
        kind,
        id
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id) VALUES($1,'create',$2,$3)",
        viewer,
        kind,
        id
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn create_group(
    pool: &PgPool,
    viewer: i64,
    parent: Option<Group>,
    name: String,
    path: &str,
) -> Result<Group> {
    let parent_id = parent.as_ref().map(|g| g.id);
    let ns = parent.as_ref().map(|g| g.namespace_id);
    let depth = parent.as_ref().map_or(1, |g| g.depth + 1);
    let full_path = parent.map_or_else(|| path.to_owned(), |g| format!("{}/{path}", g.full_path));
    let mut tx = pool.begin().await?;
    let namespace_id=sqlx::query!("INSERT INTO namespaces(kind,path,full_path,parent_id,depth) VALUES('group',$1::text,$2::text,$3,$4) RETURNING id",path,full_path,ns,depth)
        .fetch_one(&mut *tx).await?.id;
    let id = sqlx::query!(
        "INSERT INTO groups(namespace_id,name) VALUES($1,$2) RETURNING id",
        namespace_id,
        name
    )
    .fetch_one(&mut *tx)
    .await?
    .id;
    created(&mut tx, viewer, "group", id).await?;
    tx.commit().await?;
    Ok(Group {
        require_2fa: false,
        grace_days: 7,
        id,
        namespace_id,
        parent_id,
        name,
        full_path,
        depth,
        level: 50,
        description: String::new(),
        visibility: "private".into(),
        avatar_path: None,
        limited: false,
    })
}

pub async fn create_project(
    pool: &PgPool,
    viewer: i64,
    parent: impl Into<Parent>,
    name: String,
    path: &str,
    visibility: String,
) -> Result<Project> {
    let (project, tx) = begin_project(pool, viewer, parent, name, path, visibility).await?;
    tx.commit().await?;
    Ok(project)
}

pub async fn begin_project(
    pool: &PgPool,
    viewer: i64,
    parent: impl Into<Parent>,
    name: String,
    path: &str,
    visibility: String,
) -> Result<(Project, Transaction<'static, Postgres>)> {
    let Parent {
        namespace_id,
        full_path,
    } = parent.into();
    let full_path = format!("{full_path}/{path}");
    let mut tx = pool.begin().await?;
    let row=sqlx::query!("INSERT INTO projects(namespace_id,name,path,full_path,visibility) VALUES($1,$2,$3::text,$4::text,$5)
        RETURNING id,default_branch,merge_method,squash_option,only_merge_if_threads_resolved,reset_approvals_on_push,remove_source_branch_default,
        only_merge_if_pipeline_succeeds,allow_merge_on_skipped_pipeline,wiki_enabled,snippets_enabled,description",
        namespace_id,name,path,full_path,visibility).fetch_one(&mut *tx).await?;
    created(&mut tx, viewer, "project", row.id).await?;
    Ok((
        Project {
            default_branch: row.default_branch,
            archived: false,
            id: row.id,
            namespace_id,
            name,
            full_path,
            visibility,
            level: 50,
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
            avatar_path: None,
        },
        tx,
    ))
}

pub async fn members(
    pool: &PgPool,
    kind: &str,
    id: i64,
    after: i64,
    limit: i64,
) -> Result<Vec<Member>> {
    sqlx::query_as!(Member,r#"SELECT m.user_id,u.username::text as "username!",u.name,u.avatar_path,u.is_bot,m.access_level
        FROM members m JOIN users u ON u.id=m.user_id
        WHERE m.source_type=$1 AND m.source_id=$2 AND m.user_id>$3 AND (m.expires_at IS NULL OR m.expires_at>now())
        ORDER BY m.user_id LIMIT $4"#,kind,id,after,limit).fetch_all(pool).await
}

/// A person whose access comes from an ancestor group.
pub struct InheritedMember {
    pub user_id: i64,
    pub username: String,
    pub name: String,
    pub avatar_path: Option<String>,
    pub access_level: i16,
    /// The group the role comes from.
    pub group_id: i64,
    pub group_name: String,
    pub group_path: String,
}

/// The active people (never bots) with a role on a project or group through its ancestor
/// groups, each once with the highest inherited role and the nearest group that grants it,
/// by user id after `after`. People whose direct role is at least as high are left out:
/// [`members`] lists them.
pub async fn inherited_members(
    pool: &PgPool,
    kind: &str,
    id: i64,
    after: i64,
    limit: i64,
) -> Result<Vec<InheritedMember>> {
    sqlx::query_as!(
        InheritedMember,
        r#"WITH RECURSIVE ancestors(id,parent_id,distance) AS (
            SELECT n.id,n.parent_id,1 FROM projects p JOIN namespaces n ON n.id=p.namespace_id
            WHERE $1='project' AND p.id=$2
            UNION ALL
            SELECT n.id,n.parent_id,1 FROM groups g JOIN namespaces own ON own.id=g.namespace_id
            JOIN namespaces n ON n.id=own.parent_id
            WHERE $1='group' AND g.id=$2
            UNION ALL
            SELECT n.id,n.parent_id,a.distance+1 FROM ancestors a JOIN namespaces n ON n.id=a.parent_id
        ), granted AS (
            SELECT DISTINCT ON (m.user_id) m.user_id,m.access_level,g.id AS group_id,g.name AS group_name,
                n.full_path
            FROM ancestors a JOIN groups g ON g.namespace_id=a.id AND g.deleted_at IS NULL
            JOIN namespaces n ON n.id=a.id
            JOIN members m ON m.source_type='group' AND m.source_id=g.id
            WHERE m.user_id>$3 AND (m.expires_at IS NULL OR m.expires_at>now())
            ORDER BY m.user_id,m.access_level DESC,a.distance
        )
        SELECT u.id AS user_id,u.username::text AS "username!",u.name,u.avatar_path,
            g.access_level AS "access_level!",g.group_id AS "group_id!",g.group_name AS "group_name!",
            g.full_path::text AS "group_path!"
        FROM granted g JOIN users u ON u.id=g.user_id AND u.state='active' AND NOT u.is_bot
        WHERE NOT EXISTS (SELECT 1 FROM members d
            WHERE d.user_id=g.user_id AND d.source_type=$1 AND d.source_id=$2
            AND d.access_level>=g.access_level AND (d.expires_at IS NULL OR d.expires_at>now()))
        ORDER BY u.id LIMIT $4"#,
        kind,
        id,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}
pub async fn add_member(
    pool: &PgPool,
    actor: i64,
    kind: &str,
    id: i64,
    user: i64,
    level: i16,
) -> Result<Option<Member>> {
    let mut tx = pool.begin().await?;
    if !lock_owner(&mut tx, actor, kind, id).await? {
        return Ok(None);
    }
    let Some(row)=sqlx::query!(r#"SELECT username::text as "username!",name,avatar_path,is_bot FROM users WHERE id=$1 AND state='active' AND NOT is_bot FOR SHARE"#,user).fetch_optional(&mut *tx).await? else{return Ok(None)};
    sqlx::query!(
        "INSERT INTO members(user_id,source_type,source_id,access_level) VALUES($1,$2,$3,$4)",
        user,
        kind,
        id,
        level
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!("INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details) VALUES($1,'member.add',$2,$3,$4)",actor,kind,id,serde_json::json!({"user_id":user,"access_level":level})).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Some(Member {
        username: row.username,
        name: row.name,
        avatar_path: row.avatar_path,
        is_bot: row.is_bot,
        user_id: user,
        access_level: level,
    }))
}

/// Direct memberships are managed by another owner. No owner can remove their own last grant.
pub async fn change_member(
    pool: &PgPool,
    actor: i64,
    kind: &str,
    id: i64,
    user: i64,
    level: Option<i16>,
) -> Result<Option<Member>> {
    if actor == user {
        return Ok(None);
    }
    let mut tx = pool.begin().await?;
    if !lock_owner(&mut tx, actor, kind, id).await? {
        return Ok(None);
    }
    // Scoped bot grants belong to the credential lifecycle, never the members API. The
    // person whose namespace holds a project always owns it.
    let Some(old)=sqlx::query_as!(Member,r#"SELECT m.user_id,u.username::text AS "username!",u.name,u.avatar_path,u.is_bot,m.access_level FROM members m JOIN users u ON u.id=m.user_id WHERE m.source_type=$1 AND m.source_id=$2 AND m.user_id=$3 AND NOT u.is_bot
        AND NOT EXISTS(SELECT 1 FROM projects p JOIN namespaces n ON n.id=p.namespace_id
            WHERE $1='project' AND p.id=$2 AND n.kind='user' AND n.owner_user_id=m.user_id) FOR UPDATE OF m"#,kind,id,user).fetch_optional(&mut *tx).await? else{return Ok(None)};
    let action = if let Some(new) = level {
        sqlx::query!("UPDATE members SET access_level=$4,updated_at=now() WHERE source_type=$1 AND source_id=$2 AND user_id=$3",kind,id,user,new).execute(&mut *tx).await?;
        "member.update"
    } else {
        sqlx::query!(
            "DELETE FROM members WHERE source_type=$1 AND source_id=$2 AND user_id=$3",
            kind,
            id,
            user
        )
        .execute(&mut *tx)
        .await?;
        "member.remove"
    };
    let details =
        serde_json::json!({"user_id":user,"previous":old.access_level,"access_level":level});
    sqlx::query!("INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details) VALUES($1,$2,$3,$4,$5)",actor,action,kind,id,details).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Some(Member {
        access_level: level.unwrap_or(old.access_level),
        ..old
    }))
}

async fn lock_owner(
    tx: &mut Transaction<'_, Postgres>,
    actor: i64,
    kind: &str,
    id: i64,
) -> Result<bool> {
    // Serialize concurrent owner changes for the same resource before rechecking authority.
    let ns = if kind == "project" {
        sqlx::query!("SELECT namespace_id FROM projects WHERE id=$1 AND deleted_at IS NULL AND archived_at IS NULL FOR UPDATE",id).fetch_optional(&mut **tx).await?.map(|r|r.namespace_id)
    } else {
        sqlx::query!(
            "SELECT namespace_id FROM groups WHERE id=$1 AND deleted_at IS NULL FOR UPDATE",
            id
        )
        .fetch_optional(&mut **tx)
        .await?
        .map(|r| r.namespace_id)
    };
    let Some(ns) = ns else { return Ok(false) };
    // A concurrent membership change on any ancestor must finish before the recheck.
    sqlx::query!("WITH RECURSIVE lineage AS (
        SELECT id,parent_id FROM namespaces WHERE id=$1
        UNION SELECT n.id,n.parent_id FROM namespaces n JOIN lineage l ON n.id=l.parent_id)
        SELECT g.id FROM groups g JOIN lineage l ON g.namespace_id=l.id ORDER BY g.id FOR SHARE OF g",ns).fetch_all(&mut **tx).await?;
    let project = (kind == "project").then_some(id);
    Ok(sqlx::query!(
        "SELECT effective_level($1,$2,$3) AS level",
        actor,
        ns,
        project
    )
    .fetch_one(&mut **tx)
    .await?
    .level
        == Some(50))
}

//! A group's projects and direct subgroups (GitLab `GET /groups/:id/projects` and
//! `GET /groups/:id/subgroups`), keyset-paginated, holding only what the viewer can see.
//!
//! Projects: the listed namespaces (`tree`: the group, plus every non-deleted subgroup
//! with `include_subgroups`) carry the viewer's inherited group level from `group_grants`,
//! expanded once per request. Each namespace then contributes at most one page through
//! an ordered range scan of `projects_by_namespace` (creation order, by id) or
//! `projects_by_namespace_name` (name order) in a `LATERAL` subquery, and the pages are
//! merged; a page reads at most `namespaces x page size` rows however deep the cursor is.
//! A project is listed when the viewer's level (inherited group level or direct project
//! membership, what `effective_level` computes) is Guest or above, or the project is
//! internal. The name-order cursor is a project id whose name is looked up only inside
//! the listed namespaces, so a foreign id cannot probe hidden names.
//!
//! Subgroups: direct children that are not deleted and on which the viewer has a group
//! grant (inherited from an ancestor or direct), or that hold one of the viewer's direct
//! memberships (limited visibility), ordered by name and id.
use super::{Group, Project};
use sqlx::{PgPool, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectOrder {
    NameAsc,
    NameDesc,
    CreatedAsc,
    CreatedDesc,
}

pub struct ProjectFilter<'a> {
    /// The group's namespace.
    pub namespace_id: i64,
    pub viewer: i64,
    pub include_subgroups: bool,
    /// A complete ILIKE pattern with wildcards escaped.
    pub search: Option<&'a str>,
}

// `$inner` ends the per-namespace subquery (keyset condition, order, limit) and `$outer`
// merges the pages. SQL stays a literal.
macro_rules! group_projects {
    ($inner:literal, $outer:literal, $f:expr $(, $arg:expr)*) => {
        sqlx::query_as!(
            Project,
            r#"WITH RECURSIVE tree(id) AS (
                SELECT $1::bigint
                UNION ALL
                SELECT n.id FROM tree t JOIN namespaces n ON n.parent_id=t.id
                JOIN groups g ON g.namespace_id=n.id AND g.deleted_at IS NULL
                WHERE $3::bool
            ), v AS MATERIALIZED (
                SELECT t.id,coalesce(max(g.level),0)::smallint AS level FROM tree t
                LEFT JOIN group_grants($2) g ON g.namespace_id=t.id GROUP BY t.id
            )
            SELECT p.id AS "id!",p.namespace_id AS "namespace_id!",p.name AS "name!",
            p.full_path AS "full_path!",p.visibility AS "visibility!",p.description AS "description!",
            p.default_branch AS "default_branch!",p.archived AS "archived!",
            greatest(v.level,p.member_level)::smallint AS "level!",
            p.merge_method AS "merge_method!",p.squash_option AS "squash_option!",
            p.only_merge_if_threads_resolved AS "only_merge_if_threads_resolved!",
            p.reset_approvals_on_push AS "reset_approvals_on_push!",
            p.remove_source_branch_default AS "remove_source_branch_default!",
            p.only_merge_if_pipeline_succeeds AS "only_merge_if_pipeline_succeeds!",
            p.allow_merge_on_skipped_pipeline AS "allow_merge_on_skipped_pipeline!",
            p.wiki_enabled AS "wiki_enabled!",p.snippets_enabled AS "snippets_enabled!",p.avatar_path
            FROM v CROSS JOIN LATERAL (
                SELECT p.id,p.namespace_id,p.name,p.full_path::text AS full_path,p.visibility,p.description,
                p.default_branch,(p.archived_at IS NOT NULL) AS archived,p.merge_method,p.squash_option,
                p.only_merge_if_threads_resolved,p.reset_approvals_on_push,p.remove_source_branch_default,
                p.only_merge_if_pipeline_succeeds,p.allow_merge_on_skipped_pipeline,p.wiki_enabled,p.snippets_enabled,p.avatar_path,
                coalesce((SELECT m.access_level FROM members m WHERE m.source_type='project' AND m.source_id=p.id
                    AND m.user_id=$2 AND (m.expires_at IS NULL OR m.expires_at>now())),0) AS member_level
                FROM projects p WHERE p.namespace_id=v.id AND p.deleted_at IS NULL
                AND (v.level>=10 OR p.visibility='internal' OR EXISTS(SELECT 1 FROM members m
                     WHERE m.source_type='project' AND m.source_id=p.id AND m.user_id=$2
                     AND (m.expires_at IS NULL OR m.expires_at>now())))
                AND ($4::text IS NULL OR p.name ILIKE $4 OR p.path::text ILIKE $4) "#
                + $inner + ") p " + $outer,
            $f.namespace_id,
            $f.viewer,
            $f.include_subgroups,
            $f.search
            $(, $arg)*
        )
    };
}

/// One page of the group's projects; `after` is the last project id of the previous page.
pub async fn projects(
    pool: &PgPool,
    f: &ProjectFilter<'_>,
    order: ProjectOrder,
    after: Option<i64>,
    limit: i64,
) -> Result<Vec<Project>> {
    // The first page and the following ones are separate statements: a `$5 IS NULL OR`
    // keyset condition would become a filter in PostgreSQL's generic plan (which a
    // prepared statement switches to) and scan the namespace from its start.
    match (order, after) {
        (ProjectOrder::CreatedDesc, None) => {
            group_projects!(
                "ORDER BY p.id DESC LIMIT $5",
                "ORDER BY p.id DESC LIMIT $5",
                f,
                limit
            )
            .fetch_all(pool)
            .await
        }
        (ProjectOrder::CreatedDesc, Some(after)) => {
            group_projects!(
                "AND p.id<$5 ORDER BY p.id DESC LIMIT $6",
                "ORDER BY p.id DESC LIMIT $6",
                f,
                after,
                limit
            )
            .fetch_all(pool)
            .await
        }
        (ProjectOrder::CreatedAsc, None) => {
            group_projects!(
                "ORDER BY p.id ASC LIMIT $5",
                "ORDER BY p.id ASC LIMIT $5",
                f,
                limit
            )
            .fetch_all(pool)
            .await
        }
        (ProjectOrder::CreatedAsc, Some(after)) => {
            group_projects!(
                "AND p.id>$5 ORDER BY p.id ASC LIMIT $6",
                "ORDER BY p.id ASC LIMIT $6",
                f,
                after,
                limit
            )
            .fetch_all(pool)
            .await
        }
        (ProjectOrder::NameAsc, None) => {
            group_projects!(
                "ORDER BY p.name ASC,p.id ASC LIMIT $5",
                "ORDER BY p.name ASC,p.id ASC LIMIT $5",
                f,
                limit
            )
            .fetch_all(pool)
            .await
        }
        (ProjectOrder::NameAsc, Some(after)) => {
            group_projects!(
                "AND (p.name,p.id)>((SELECT c.name FROM projects c
                WHERE c.id=$5 AND c.namespace_id IN (SELECT id FROM tree)),$5)
            ORDER BY p.name ASC,p.id ASC LIMIT $6",
                "ORDER BY p.name ASC,p.id ASC LIMIT $6",
                f,
                after,
                limit
            )
            .fetch_all(pool)
            .await
        }
        (ProjectOrder::NameDesc, None) => {
            group_projects!(
                "ORDER BY p.name DESC,p.id DESC LIMIT $5",
                "ORDER BY p.name DESC,p.id DESC LIMIT $5",
                f,
                limit
            )
            .fetch_all(pool)
            .await
        }
        (ProjectOrder::NameDesc, Some(after)) => {
            group_projects!(
                "AND (p.name,p.id)<((SELECT c.name FROM projects c
                WHERE c.id=$5 AND c.namespace_id IN (SELECT id FROM tree)),$5)
            ORDER BY p.name DESC,p.id DESC LIMIT $6",
                "ORDER BY p.name DESC,p.id DESC LIMIT $6",
                f,
                after,
                limit
            )
            .fetch_all(pool)
            .await
        }
    }
}

/// One page of the group's direct subgroups the viewer can see, by name; `after` is the
/// last group id of the previous page (looked up among the group's children only).
///
/// A subgroup is listed when the viewer has a role on it (an inherited or direct group
/// grant), or, with no role, when one of the viewer's direct memberships lies inside it
/// (`member_paths`; listed with `limited`). The second set is derived from the viewer's
/// membership paths (the child segment below the parent), not by testing every child.
pub async fn subgroups(
    pool: &PgPool,
    parent: &Group,
    viewer: i64,
    search: Option<&str>,
    after: Option<i64>,
    limit: i64,
) -> Result<Vec<Group>> {
    sqlx::query_as!(
        Group,
        r#"WITH inside AS MATERIALIZED (
            SELECT DISTINCT ($7::text||'/'||split_part(substr(m.path,length($7::text)+2),'/',1))::citext AS path
            FROM member_paths($2) m WHERE left(m.path,length($7::text)+1)=$7::text||'/'
        )
        SELECT g.id,g.require_2fa,g.two_factor_grace_days AS grace_days,g.namespace_id,g.name,
        n.full_path::text AS "full_path!",$3::bigint AS "parent_id?",n.depth,
        coalesce(a.level,0)::smallint AS "level!",g.description,g.visibility,g.avatar_path,
        (coalesce(a.level,0)<10) AS "limited!"
        FROM namespaces n JOIN groups g ON g.namespace_id=n.id AND g.deleted_at IS NULL
        LEFT JOIN (SELECT namespace_id,max(level) AS level FROM group_grants($2) GROUP BY namespace_id) a
          ON a.namespace_id=n.id
        WHERE n.parent_id=$1
        AND (a.level>=10 OR n.full_path IN (SELECT path FROM inside))
        AND ($4::text IS NULL OR g.name ILIKE $4 OR n.path::text ILIKE $4)
        AND ($5::bigint IS NULL OR (g.name,g.id)>((SELECT c.name FROM groups c
             JOIN namespaces cn ON cn.id=c.namespace_id WHERE c.id=$5 AND cn.parent_id=$1),$5))
        ORDER BY g.name,g.id LIMIT $6"#,
        parent.namespace_id,
        viewer,
        parent.id,
        search,
        after,
        limit,
        &parent.full_path
    )
    .fetch_all(pool)
    .await
}

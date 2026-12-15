//! User pickers.
//!
//! - `GET /users?search=&cursor=&per_page=&exclude_project_id=|exclude_group_id=`: the
//!   instance directory for "Invite members". Signed-in callers only, rate-limited; public
//!   profile fields of active humans (never e-mail addresses, state or admin flags, never
//!   blocked or pending users or bots), by username with keyset paging. An empty search
//!   lists everyone from the start; an exclusion leaves out the direct members of a
//!   project or group the caller can read (hidden ones are 404, so the filter cannot
//!   probe private membership).
//! - `GET /projects/:id/users` and `GET /groups/:id/users`: the people who can be picked
//!   there (assignees, reviewers, author and assignee filters): active human members of
//!   it and of every ancestor group with their highest role, by username, keyset paged.
//!   Readers of the project or group only; anything hidden is 404.
use super::*;
use crate::namespaces::Bucket;
use axum::extract::{Path, Query};
use bigit_db::issues::Exclude;
use serde::Deserialize;

pub(super) fn register(mut app: axum::Router) -> axum::Router {
    app = api::project_users(app, project_users);
    app = api::group_users(app, group_users);
    api::users_lookup(app, lookup)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    search: Option<String>,
    cursor: Option<String>,
    per_page: Option<i64>,
    exclude_project_id: Option<i64>,
    exclude_group_id: Option<i64>,
}

/// A keyset cursor is a lowercased username (what `X-Next-Cursor` returns).
fn cursor(value: Option<String>) -> Result<Option<String>> {
    match value {
        None => Ok(None),
        Some(c)
            if (1..=64).contains(&c.len())
                && c.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-')
                }) =>
        {
            Ok(Some(c))
        }
        Some(_) => Err(BAD),
    }
}

async fn lookup(a: Authorized, Query(p): Query<Params>, uri: OriginalUri) -> Result<Response> {
    let search = p.search.as_deref().unwrap_or("").trim().to_lowercase();
    let size = p.per_page.unwrap_or(20);
    let after = cursor(p.cursor)?;
    let exclude = match (p.exclude_project_id, p.exclude_group_id) {
        (None, None) => None,
        (Some(id), None) if id > 0 => Some(("project", id)),
        (None, Some(id)) if id > 0 => Some(("group", id)),
        _ => return Err(BAD),
    };
    if search.chars().count() > 64
        || search.chars().any(char::is_control)
        || !(1..=20).contains(&size)
    {
        return Err(BAD);
    }
    a.limit(Bucket::UserLookup).await?;
    if let Some((kind, id)) = exclude {
        crate::namespaces::readable(&a.pool, a.viewer, kind, id).await?;
    }
    let rows = bigit_db::issues::lookup(
        &a.pool,
        &search,
        after.as_deref(),
        exclude.map(|(source_type, source_id)| Exclude {
            source_type,
            source_id,
        }),
        size + 1,
    )
    .await
    .map_err(internal)?;
    let views: Vec<UserRef> = rows
        .into_iter()
        .map(|u| UserRef {
            id: u.id,
            username: u.username,
            name: u.name,
            avatar_path: u.avatar_path,
            is_bot: u.is_bot,
        })
        .collect();
    paged(views, size, |u| u.username.to_lowercase(), &uri)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScopedParams {
    search: Option<String>,
    cursor: Option<String>,
    per_page: Option<i64>,
}

async fn project_users(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<ScopedParams>,
    uri: OriginalUri,
) -> Result<Response> {
    let scope = project(&a, &id, false, false).await?;
    scoped(&a, Some(scope.id), scope.namespace_id, q, &uri).await
}

async fn group_users(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<ScopedParams>,
    uri: OriginalUri,
) -> Result<Response> {
    let group = group(&a, &id).await?;
    scoped(&a, None, group.namespace_id, q, &uri).await
}

async fn scoped(
    a: &Authorized,
    project: Option<i64>,
    namespace_id: i64,
    q: ScopedParams,
    uri: &OriginalUri,
) -> Result<Response> {
    let size = page_size(q.per_page)?;
    let after = cursor(q.cursor)?;
    let pattern = q
        .search
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(contains_pattern)
        .transpose()?;
    let rows = db::assignable_users(
        &a.pool,
        project,
        namespace_id,
        pattern.as_deref(),
        after.as_deref(),
        size + 1,
    )
    .await
    .map_err(internal)?;
    let views: Vec<api::ProjectMember> = rows
        .into_iter()
        .map(|m| api::ProjectMember {
            id: m.id,
            username: m.username,
            name: m.name,
            avatar_path: m.avatar_path,
            access_level: m.access_level,
        })
        .collect();
    paged(views, size, |m| m.username.to_lowercase(), uri)
}

#[cfg(test)]
mod tests {
    use crate::authorization_tests::request;
    use crate::identity::tests::{TestSession, signed_in};
    use axum::body::to_bytes;
    use bigit_db::PgPool;
    use serde_json::{Value, json};

    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn lookup_is_private_and_prefix_only(pool: PgPool) {
        let me = signed_in(&pool, false, false).await;
        for (name, state, bot) in [
            ("Alice Example", "active", false),
            ("Alicia Blocked", "blocked", false),
            ("Ali Bot", "active", true),
            ("Bob Alison", "active", false),
        ] {
            let username = name.split(' ').next().unwrap().to_lowercase();
            sqlx::query!(
                "INSERT INTO users(username,email,name,state,is_bot) VALUES($1::text,$1::text||'@example.test',$2,$3,$4)",
                format!("{username}_{}", if bot { "bot" } else { state }),
                name,
                state,
                bot
            )
            .execute(&pool)
            .await
            .unwrap();
        }
        assert_eq!(
            request(&pool, "GET", "/users?search=ali", None, None, Value::Null)
                .await
                .status(),
            404
        );
        for bad in [
            "/users?search=a&per_page=21",
            "/users?search=a&per_page=0",
            "/users?search=a&email=x",
            "/users?cursor=Alice",
            "/users?cursor=a%20b",
            "/users?exclude_project_id=1&exclude_group_id=1",
            "/users?exclude_project_id=0",
            "/users?exclude_group_id=-3",
        ] {
            assert_eq!(
                request(&pool, "GET", bad, Some(&me), None, Value::Null)
                    .await
                    .status(),
                400,
                "{bad}"
            );
        }
        let response = request(
            &pool,
            "GET",
            "/users?search=ALI",
            Some(&me),
            None,
            json!(null),
        )
        .await;
        assert_eq!(response.status(), 200);
        let found: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap())
                .unwrap();
        let names: Vec<&str> = found
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["name"].as_str().unwrap())
            .collect();
        // Prefix of the username or the name only; blocked users and bots never appear.
        assert_eq!(names, ["Alice Example"]);
        let user = &found[0];
        let mut keys: Vec<&str> = user
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["avatar_path", "id", "is_bot", "name", "username"]);
        let by_name: Value = serde_json::from_slice(
            &to_bytes(
                request(
                    &pool,
                    "GET",
                    "/users?search=bob%20al",
                    Some(&me),
                    None,
                    Value::Null,
                )
                .await
                .into_body(),
                1 << 20,
            )
            .await
            .unwrap(),
        )
        .unwrap();
        assert_eq!(by_name[0]["name"], "Bob Alison");
    }

    async fn body(response: axum::response::Response) -> (u16, Option<String>, Value) {
        let status = response.status().as_u16();
        let next = response
            .headers()
            .get("x-next-cursor")
            .map(|v| v.to_str().unwrap().to_owned());
        let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, next, value)
    }

    async fn get(
        pool: &PgPool,
        who: Option<&TestSession>,
        path: String,
    ) -> (u16, Option<String>, Value) {
        body(request(pool, "GET", &path, who, None, Value::Null).await).await
    }

    fn usernames(found: &Value) -> Vec<String> {
        found
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["username"].as_str().unwrap().to_owned())
            .collect()
    }

    async fn person(pool: &PgPool, username: &str, state: &str, bot: bool) -> i64 {
        sqlx::query!(
            "INSERT INTO users(username,email,name,state,is_bot) VALUES($1::text,$1::text||'@example.test',$2,$3,$4)",
            username,
            format!("{username} Person"),
            state,
            bot
        )
        .execute(pool)
        .await
        .unwrap();
        bigit_db::issues::user_id(pool, username)
            .await
            .unwrap()
            .unwrap()
    }

    /// Owner `me` creates group `team` with private project `team/code`.
    async fn team(pool: &PgPool, me: &TestSession) -> (i64, i64) {
        let (_, _, group) = body(
            request(
                pool,
                "POST",
                "/groups",
                Some(me),
                None,
                json!({"name":"Team","path":"team"}),
            )
            .await,
        )
        .await;
        let (_, _, project) = body(
            request(
                pool,
                "POST",
                "/projects",
                Some(me),
                None,
                json!({"name":"Code","path":"code","namespace_id":group["namespace_id"],"visibility":"private"}),
            )
            .await,
        )
        .await;
        (
            group["id"].as_i64().unwrap(),
            project["id"].as_i64().unwrap(),
        )
    }

    async fn add(pool: &PgPool, me: &TestSession, source: &str, user: i64, level: i16) {
        let status = request(
            pool,
            "POST",
            &format!("{source}/members"),
            Some(me),
            None,
            json!({"user_id": user, "access_level": level}),
        )
        .await
        .status();
        assert_eq!(status, 200, "{source} {user}");
    }

    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn lookup_lists_everyone_in_pages_and_excludes_direct_members(pool: PgPool) {
        let me = signed_in(&pool, false, false).await;
        let outsider = signed_in(&pool, false, false).await;
        let mut ids = Vec::new();
        for n in 0..25 {
            ids.push(person(&pool, &format!("pick_{n:02}"), "active", false).await);
        }
        person(&pool, "pick_pending", "pending", false).await;
        person(&pool, "pick_blocked", "blocked", false).await;
        person(&pool, "pick_bot", "active", true).await;
        // An empty search lists everyone from the start, by username, in pages.
        let (status, next, first) =
            body(request(&pool, "GET", "/users", Some(&me), None, Value::Null).await).await;
        assert_eq!(status, 200);
        assert_eq!(first.as_array().unwrap().len(), 20);
        assert_eq!(usernames(&first)[0], "pick_00");
        assert_eq!(next.as_deref(), Some("pick_19"));
        let (_, next, rest) = body(
            request(
                &pool,
                "GET",
                "/users?cursor=pick_19",
                Some(&me),
                None,
                Value::Null,
            )
            .await,
        )
        .await;
        let rest = usernames(&rest);
        assert_eq!(
            rest[..5],
            ["pick_20", "pick_21", "pick_22", "pick_23", "pick_24"]
        );
        // Then the two signed-in users; never pending, blocked or bot accounts.
        assert_eq!(rest.len(), 7);
        assert!(rest[5].starts_with("user_") && rest[6].starts_with("user_"));
        assert_eq!(next, None);
        // A prefix search pages the same way.
        let (_, next, page) = body(
            request(
                &pool,
                "GET",
                "/users?search=PICK_1&per_page=4",
                Some(&me),
                None,
                Value::Null,
            )
            .await,
        )
        .await;
        assert_eq!(
            usernames(&page),
            ["pick_10", "pick_11", "pick_12", "pick_13"]
        );
        assert_eq!(next.as_deref(), Some("pick_13"));
        // No e-mail addresses in any item.
        assert!(
            page.as_array()
                .unwrap()
                .iter()
                .all(|u| u.get("email").is_none())
        );

        let (group, project) = team(&pool, &me).await;
        add(&pool, &me, &format!("/projects/{project}"), ids[0], 30).await;
        add(&pool, &me, &format!("/groups/{group}"), ids[1], 30).await;
        let (status, _, found) = get(
            &pool,
            Some(&me),
            format!("/users?search=pick_0&exclude_project_id={project}"),
        )
        .await;
        assert_eq!(status, 200);
        // Direct project members are left out; group members can still be added.
        let found = usernames(&found);
        assert!(!found.contains(&"pick_00".to_owned()));
        assert!(found.contains(&"pick_01".to_owned()));
        let (_, _, found) = get(
            &pool,
            Some(&me),
            format!("/users?search=pick_0&exclude_group_id={group}"),
        )
        .await;
        let found = usernames(&found);
        assert!(found.contains(&"pick_00".to_owned()));
        assert!(!found.contains(&"pick_01".to_owned()));
        // The owner is a direct member of both and is excluded from both.
        let (_, _, found) = get(
            &pool,
            Some(&me),
            format!("/users?search=user_&exclude_group_id={group}"),
        )
        .await;
        assert!(
            found
                .as_array()
                .unwrap()
                .iter()
                .all(|u| u["id"] != me.user_id)
        );
        assert!(
            found
                .as_array()
                .unwrap()
                .iter()
                .any(|u| u["id"] == outsider.user_id)
        );
        // A project or group the caller cannot read is hidden.
        for query in [
            format!("/users?exclude_project_id={project}"),
            format!("/users?exclude_group_id={group}"),
            "/users?exclude_project_id=999999".to_owned(),
        ] {
            assert_eq!(
                request(&pool, "GET", &query, Some(&outsider), None, Value::Null)
                    .await
                    .status(),
                404,
                "{query}"
            );
        }
        // A personal access token with read_api may look users up.
        let token = crate::authorization_tests::tokens::token_of(
            &pool,
            outsider.user_id,
            &["read_api"],
            "live",
        )
        .await;
        let (status, _, found) = body(
            request(
                &pool,
                "GET",
                "/users?search=pick_2",
                None,
                Some(&token),
                Value::Null,
            )
            .await,
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(found.as_array().unwrap().len(), 5);
    }

    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn project_and_group_users_are_members_by_username(pool: PgPool) {
        let me = signed_in(&pool, false, false).await;
        let guest = signed_in(&pool, false, false).await;
        let outsider = signed_in(&pool, false, false).await;
        let (group, project) = team(&pool, &me).await;
        let alice = person(&pool, "alice", "active", false).await;
        let bob = person(&pool, "bob", "active", false).await;
        let carol = person(&pool, "carol", "active", false).await;
        add(&pool, &me, &format!("/groups/{group}"), alice, 30).await;
        add(&pool, &me, &format!("/projects/{project}"), alice, 10).await;
        add(&pool, &me, &format!("/projects/{project}"), bob, 20).await;
        add(&pool, &me, &format!("/projects/{project}"), carol, 20).await;
        add(
            &pool,
            &me,
            &format!("/projects/{project}"),
            guest.user_id,
            10,
        )
        .await;
        // Blocked members are never offered.
        sqlx::query!("UPDATE users SET state='blocked' WHERE id=$1", carol)
            .execute(&pool)
            .await
            .unwrap();

        let projects = format!("/projects/{project}/users");
        let groups = format!("/groups/{group}/users");
        // Anonymous callers and people without access see nothing (404, not 403).
        for path in [&projects, &groups] {
            assert_eq!(get(&pool, None, path.clone()).await.0, 404);
            assert_eq!(get(&pool, Some(&outsider), path.clone()).await.0, 404);
        }
        // The lowest role (Guest) may list the project's people.
        let (status, next, found) = get(&pool, Some(&guest), projects.clone()).await;
        assert_eq!(status, 200);
        assert_eq!(next, None);
        let names = usernames(&found);
        assert_eq!(names[..2], ["alice", "bob"]);
        assert_eq!(names.len(), 4, "{names:?}");
        assert_eq!(
            found[0]["access_level"], 30,
            "highest of group and project role"
        );
        assert_eq!(found[1]["access_level"], 20);
        assert!(
            found
                .as_array()
                .unwrap()
                .iter()
                .all(|u| u.get("email").is_none())
        );
        // A project-only member is no member of the group but sees it limited (GitLab's
        // members autocomplete answers with `read_group`): the group's people only, never
        // the project-only members.
        let (status, _, found) = get(&pool, Some(&guest), groups.clone()).await;
        assert_eq!(status, 200);
        let names = usernames(&found);
        assert_eq!(names[0], "alice");
        assert_eq!(names.len(), 2, "alice and the owner: {names:?}");
        let (status, _, found) = get(&pool, Some(&me), groups.clone()).await;
        assert_eq!(status, 200);
        let names = usernames(&found);
        assert_eq!(names[0], "alice");
        assert_eq!(names.len(), 2, "alice and the owner: {names:?}");
        // Search narrows by username or name; paging follows the username.
        let (_, _, found) = get(&pool, Some(&me), format!("{projects}?search=Bob%20Per")).await;
        assert_eq!(usernames(&found), ["bob"]);
        let (_, next, found) = get(&pool, Some(&me), format!("{projects}?per_page=1")).await;
        assert_eq!(usernames(&found), ["alice"]);
        assert_eq!(next.as_deref(), Some("alice"));
        let (_, _, found) = get(
            &pool,
            Some(&me),
            format!("{projects}?per_page=1&cursor=alice"),
        )
        .await;
        assert_eq!(usernames(&found), ["bob"]);
        for bad in ["?per_page=101", "?cursor=Bob", "?search=a&x=1"] {
            assert_eq!(
                get(&pool, Some(&me), format!("{projects}{bad}")).await.0,
                400,
                "{bad}"
            );
        }
        // A personal access token with read_api works.
        let token = crate::authorization_tests::tokens::token_of(
            &pool,
            guest.user_id,
            &["read_api"],
            "live",
        )
        .await;
        let status = request(&pool, "GET", &projects, None, Some(&token), Value::Null)
            .await
            .status();
        assert_eq!(status, 200);
    }
}

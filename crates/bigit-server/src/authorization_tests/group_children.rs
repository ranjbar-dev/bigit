//! `GET /groups/:id/projects` and `GET /groups/:id/subgroups`: who may list, what each
//! caller sees, search, orderings and keyset pages.
use super::*;
use bigit_db::namespaces::children::{self, ProjectFilter, ProjectOrder};
use std::collections::HashSet;

async fn group(pool: &PgPool, owner: &TestSession, path: &str, parent: Option<&Value>) -> Value {
    let mut body = json!({"name":path,"path":path});
    if let Some(p) = parent {
        body["parent_id"] = p["id"].clone();
    }
    ok(request(pool, "POST", "/groups", Some(owner), None, body).await).await
}

async fn project(
    pool: &PgPool,
    owner: &TestSession,
    group: &Value,
    path: &str,
    vis: &str,
) -> Value {
    ok(request(
        pool,
        "POST",
        "/projects",
        Some(owner),
        None,
        json!({"name":path,"path":path,"namespace_id":group["namespace_id"],"visibility":vis}),
    )
    .await)
    .await
}

async fn grant(pool: &PgPool, owner: &TestSession, path: &str, user: &TestSession, level: i16) {
    ok(request(
        pool,
        "POST",
        &format!("{path}/members"),
        Some(owner),
        None,
        json!({"user_id":user.user_id,"access_level":level}),
    )
    .await)
    .await;
}

/// The status, body and `X-Next-Cursor` of a list request.
async fn list(
    pool: &PgPool,
    path: &str,
    session: Option<&TestSession>,
    token: Option<&str>,
) -> (u16, Value, Option<String>) {
    let response = request(pool, "GET", path, session, token, Value::Null).await;
    let status = response.status().as_u16();
    let next = response
        .headers()
        .get("x-next-cursor")
        .map(|v| v.to_str().unwrap().to_owned());
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body, next)
}

fn names(body: &Value) -> Vec<String> {
    body.as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_owned())
        .collect()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn group_children_authorization_matrix(pool: PgPool) {
    let owner = signed_in(&pool, false, false).await;
    let guest = signed_in(&pool, false, false).await;
    let sub_guest = signed_in(&pool, false, false).await;
    let project_member = signed_in(&pool, false, false).await;
    let outsider = signed_in(&pool, false, false).await;
    let team = group(&pool, &owner, "team", None).await;
    let sub = group(&pool, &owner, "sub", Some(&team)).await;
    let alpha = project(&pool, &owner, &team, "alpha", "private").await;
    project(&pool, &owner, &team, "beta", "internal").await;
    project(&pool, &owner, &sub, "gamma", "private").await;
    let team_path = format!("/groups/{}", team["id"]);
    grant(&pool, &owner, &team_path, &guest, 10).await;
    grant(
        &pool,
        &owner,
        &format!("/groups/{}", sub["id"]),
        &sub_guest,
        10,
    )
    .await;
    grant(
        &pool,
        &owner,
        &format!("/projects/{}", alpha["id"]),
        &project_member,
        30,
    )
    .await;
    let guest_token = tokens::token_of(&pool, guest.user_id, &["read_api"], "live").await;
    let outsider_token = tokens::token_of(&pool, outsider.user_id, &["read_api"], "live").await;

    // Hidden group: anonymous, a signed-in non-member (although the group holds an
    // internal project) and a non-member's token all get 404, by id and by path.
    for key in [team["id"].to_string(), "team".to_owned()] {
        for suffix in ["projects", "subgroups"] {
            let path = format!("/groups/{key}/{suffix}");
            for (session, token) in [
                (None, None),
                (Some(&outsider), None),
                (None, Some(outsider_token.as_str())),
            ] {
                assert_eq!(list(&pool, &path, session, token).await.0, 404, "{path}");
            }
        }
    }
    // A member of one of its projects only, and a Guest of a subgroup only, see the group
    // limited (`limited_groups.rs`): their own project or subgroup, plus internal
    // projects any signed-in user sees.
    let (status, body, _) = list(
        &pool,
        "/groups/team/projects?order_by=name",
        Some(&project_member),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(names(&body), ["alpha", "beta"]);
    let (_, body, _) = list(&pool, "/groups/team/subgroups", Some(&project_member), None).await;
    assert!(body.as_array().unwrap().is_empty());
    let (status, body, _) = list(&pool, "/groups/team/subgroups", Some(&sub_guest), None).await;
    assert_eq!(status, 200);
    assert_eq!(names(&body), ["sub"]);
    let (_, body, _) = list(
        &pool,
        "/groups/team/projects?order_by=name",
        Some(&sub_guest),
        None,
    )
    .await;
    assert_eq!(names(&body), ["beta"]);
    assert_eq!(
        list(&pool, "/groups/999999/projects", Some(&owner), None)
            .await
            .0,
        404
    );

    // Guest (the lowest allowed role), by session and by `read_api` token, sees the
    // group's projects (inherited Guest), the subgroup, and with `include_subgroups` the
    // subgroup's projects.
    for (session, token) in [(Some(&guest), None), (None, Some(guest_token.as_str()))] {
        let (status, body, next) = list(
            &pool,
            &format!("{team_path}/projects?order_by=name"),
            session,
            token,
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(names(&body), ["alpha", "beta"]);
        assert!(next.is_none());
        let first = &body[0];
        assert_eq!(first["access_level"], 10);
        assert_eq!(first["visibility"], "private");
        assert_eq!(first["full_path"], "team/alpha");
        assert_eq!(first["description"], "");
        let (_, body, _) = list(
            &pool,
            "/groups/team/projects?order_by=name&include_subgroups=true",
            session,
            token,
        )
        .await;
        assert_eq!(names(&body), ["alpha", "beta", "gamma"]);
        let (status, body, _) = list(&pool, "/groups/team/subgroups", session, token).await;
        assert_eq!(status, 200);
        assert_eq!(names(&body), ["sub"]);
        assert_eq!(body[0]["parent_id"], team["id"]);
        assert_eq!(body[0]["access_level"], 10);
        assert_eq!(body[0]["full_path"], "team/sub");
    }
    // A Guest of the subgroup only lists the subgroup (by URL-encoded path).
    let (status, body, _) =
        list(&pool, "/groups/team%2Fsub/projects", Some(&sub_guest), None).await;
    assert_eq!(status, 200);
    assert_eq!(names(&body), ["gamma"]);
    // The project member's own level wins over the inherited one.
    grant(
        &pool,
        &owner,
        &format!("/projects/{}", alpha["id"]),
        &guest,
        40,
    )
    .await;
    let (_, body, _) = list(
        &pool,
        &format!("{team_path}/projects?order_by=name"),
        Some(&guest),
        None,
    )
    .await;
    assert_eq!(body[0]["access_level"], 40);
    assert_eq!(body[1]["access_level"], 10);

    // The SQL predicate itself: a viewer without a grant on the group gets only the
    // internal project, never the private ones (defense in depth below the 404).
    let rows = children::projects(
        &pool,
        &ProjectFilter {
            namespace_id: team["namespace_id"].as_i64().unwrap(),
            viewer: outsider.user_id,
            include_subgroups: true,
            search: None,
        },
        ProjectOrder::NameAsc,
        None,
        100,
    )
    .await
    .unwrap();
    assert_eq!(
        rows.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["beta"]
    );
    assert_eq!(rows[0].level, 0);
    let rows = children::projects(
        &pool,
        &ProjectFilter {
            namespace_id: team["namespace_id"].as_i64().unwrap(),
            viewer: project_member.user_id,
            include_subgroups: true,
            search: None,
        },
        ProjectOrder::NameAsc,
        None,
        100,
    )
    .await
    .unwrap();
    assert_eq!(
        rows.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["alpha", "beta"]
    );

    // Soft-deleted projects and subgroups (with their projects) are not listed; a
    // deleted group is hidden.
    sqlx::query!(
        "UPDATE projects SET deleted_at=now() WHERE id=$1",
        alpha["id"].as_i64().unwrap()
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE groups SET deleted_at=now() WHERE id=$1",
        sub["id"].as_i64().unwrap()
    )
    .execute(&pool)
    .await
    .unwrap();
    let (_, body, _) = list(
        &pool,
        &format!("{team_path}/projects?include_subgroups=true"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(names(&body), ["beta"]);
    let (_, body, _) = list(&pool, &format!("{team_path}/subgroups"), Some(&owner), None).await;
    assert!(body.as_array().unwrap().is_empty());
    assert_eq!(
        list(&pool, "/groups/team%2Fsub/projects", Some(&owner), None)
            .await
            .0,
        404
    );
}

/// Follows `X-Next-Cursor` from `path` and returns every page's names.
async fn walk(pool: &PgPool, owner: &TestSession, path: &str) -> Vec<Vec<String>> {
    let mut pages = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let url = match &cursor {
            Some(c) => format!("{path}&cursor={c}"),
            None => path.to_owned(),
        };
        let (status, body, next) = list(pool, &url, Some(owner), None).await;
        assert_eq!(status, 200, "{url}");
        pages.push(names(&body));
        match next {
            Some(n) => cursor = Some(n),
            None => return pages,
        }
        assert!(pages.len() < 20, "paging does not end");
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn group_children_search_order_and_pages(pool: PgPool) {
    let owner = signed_in(&pool, false, false).await;
    let team = group(&pool, &owner, "team", None).await;
    let sub = group(&pool, &owner, "sub", Some(&team)).await;
    // Created in this order; names are lowercase so collation does not matter.
    let created = ["delta", "alpha", "echo", "charlie", "bravo"];
    for name in created {
        project(&pool, &owner, &team, name, "private").await;
    }
    for name in ["foxtrot", "able"] {
        project(&pool, &owner, &sub, name, "internal").await;
    }
    sqlx::query!(
        "UPDATE projects SET description='The first project' WHERE full_path='team/delta'"
    )
    .execute(&pool)
    .await
    .unwrap();
    let base = format!("/groups/{}/projects", team["id"]);

    // Every ordering, two per page, across the group and its subgroup: no duplicates,
    // nothing skipped, and the documented order.
    let all = [
        "delta", "alpha", "echo", "charlie", "bravo", "foxtrot", "able",
    ];
    let mut by_name = all.to_vec();
    by_name.sort_unstable();
    for (query, expected) in [
        ("order_by=name", by_name.clone()),
        (
            "order_by=name&sort=desc",
            by_name.iter().rev().copied().collect(),
        ),
        ("order_by=created_at&sort=asc", all.to_vec()),
        ("order_by=created_at", all.iter().rev().copied().collect()),
        ("sort=desc", all.iter().rev().copied().collect()),
    ] {
        let pages = walk(
            &pool,
            &owner,
            &format!("{base}?{query}&include_subgroups=true&per_page=2"),
        )
        .await;
        assert_eq!(pages.len(), 4, "{query}");
        assert!(pages[..3].iter().all(|p| p.len() == 2), "{query}");
        let flat: Vec<String> = pages.concat();
        assert_eq!(
            flat.iter().collect::<HashSet<_>>().len(),
            flat.len(),
            "{query}"
        );
        assert_eq!(flat, expected, "{query}");
    }
    // Without `include_subgroups`, only the group's own projects.
    let pages = walk(&pool, &owner, &format!("{base}?order_by=name&per_page=3")).await;
    assert_eq!(
        pages.concat(),
        ["alpha", "bravo", "charlie", "delta", "echo"]
    );
    // The `Link` header keeps the filters.
    let response = request(
        &pool,
        "GET",
        &format!("{base}?order_by=name&search=a&per_page=1"),
        Some(&owner),
        None,
        Value::Null,
    )
    .await;
    let link = response.headers()["link"].to_str().unwrap().to_owned();
    assert!(
        link.contains("order_by=name") && link.contains("search=a"),
        "{link}"
    );
    assert!(link.contains("per_page=1&cursor="), "{link}");

    // Search: case-insensitive on name or path, wildcards are literal.
    let (_, body, _) = list(
        &pool,
        &format!("{base}?search=HA&order_by=name&include_subgroups=true"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(names(&body), ["alpha", "charlie"]);
    let (status, body, _) = list(&pool, &format!("{base}?search=%25"), Some(&owner), None).await;
    assert_eq!(status, 200);
    assert!(body.as_array().unwrap().is_empty());
    let (_, body, _) = list(&pool, &format!("{base}?search=delt"), Some(&owner), None).await;
    assert_eq!(names(&body), ["delta"]);
    assert_eq!(body[0]["description"], "The first project");
    // Searching and paging together.
    let pages = walk(
        &pool,
        &owner,
        &format!("{base}?search=a&order_by=name&include_subgroups=true&per_page=2"),
    )
    .await;
    assert_eq!(
        pages.concat(),
        ["able", "alpha", "bravo", "charlie", "delta"]
    );
    // A cursor from outside the listed namespaces matches nothing in name order.
    let other = group(&pool, &owner, "other", None).await;
    let foreign = project(&pool, &owner, &other, "zulu", "private").await;
    let (status, body, _) = list(
        &pool,
        &format!("{base}?order_by=name&cursor={}", foreign["id"]),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert!(body.as_array().unwrap().is_empty());

    // Invalid parameters.
    for query in [
        "order_by=updated_at",
        "order_by=last_activity_at",
        "sort=up",
        "per_page=0",
        "per_page=101",
        "cursor=0",
        "cursor=-1",
        "include_subgroups=maybe",
        "search=",
        "unknown=1",
    ] {
        assert_eq!(
            list(&pool, &format!("{base}?{query}"), Some(&owner), None)
                .await
                .0,
            400,
            "{query}"
        );
    }

    // Subgroups: by name, paged, searchable; grandchildren are not direct subgroups.
    for name in ["zeta", "kilo", "mike"] {
        group(&pool, &owner, name, Some(&team)).await;
    }
    group(&pool, &owner, "deep", Some(&sub)).await;
    let subgroups = format!("/groups/{}/subgroups", team["id"]);
    let pages = walk(&pool, &owner, &format!("{subgroups}?per_page=2")).await;
    assert_eq!(pages.len(), 2);
    assert_eq!(pages.concat(), ["kilo", "mike", "sub", "zeta"]);
    let (_, body, _) = list(&pool, &format!("{subgroups}?search=I"), Some(&owner), None).await;
    assert_eq!(names(&body), ["kilo", "mike"]);
    for query in ["per_page=0", "cursor=0", "search=", "order_by=name"] {
        assert_eq!(
            list(&pool, &format!("{subgroups}?{query}"), Some(&owner), None)
                .await
                .0,
            400,
            "{query}"
        );
    }
}

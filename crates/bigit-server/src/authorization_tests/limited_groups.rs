//! Limited group visibility (docs/SECURITY.md §3 "Limited group visibility"): a person
//! with no role in a group who is a direct member of a project or subgroup inside it sees
//! the group (and each ancestor on the way) read-only, with only what they may see, and
//! nothing else in the group starts answering.
use super::*;

async fn post(pool: &PgPool, s: &TestSession, path: &str, body: Value) -> Value {
    ok(request(pool, "POST", path, Some(s), None, body).await).await
}

async fn group(pool: &PgPool, owner: &TestSession, path: &str, parent: Option<&Value>) -> Value {
    let mut body = json!({"name":path,"path":path});
    if let Some(p) = parent {
        body["parent_id"] = p["id"].clone();
    }
    post(pool, owner, "/groups", body).await
}

async fn project(pool: &PgPool, owner: &TestSession, group: &Value, path: &str) -> Value {
    post(
        pool,
        owner,
        "/projects",
        json!({"name":path,"path":path,"namespace_id":group["namespace_id"],"visibility":"private"}),
    )
    .await
}

async fn grant(pool: &PgPool, owner: &TestSession, path: String, user: &TestSession, level: i16) {
    post(
        pool,
        owner,
        &format!("{path}/members"),
        json!({"user_id":user.user_id,"access_level":level}),
    )
    .await;
}

/// Status and body text of a request.
async fn get(
    pool: &PgPool,
    path: &str,
    session: Option<&TestSession>,
    token: Option<&str>,
) -> (u16, String) {
    let response = request(pool, "GET", path, session, token, Value::Null).await;
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

async fn status(pool: &PgPool, method: &str, path: &str, s: &TestSession, body: Value) -> u16 {
    request(pool, method, path, Some(s), None, body)
        .await
        .status()
        .as_u16()
}

fn names(body: &str) -> Vec<String> {
    let value: Value = serde_json::from_str(body).unwrap();
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            v.get("name")
                .or_else(|| v.get("title"))
                .and_then(Value::as_str)
                .unwrap()
                .to_owned()
        })
        .collect()
}

/// The tree every test uses: private group `team` with projects `team/shown` and the
/// hidden sibling `team/hiddensib`, subgroup `team/inner` with `team/inner/deep`, and the
/// hidden subgroup `team/hiddensub` with `team/hiddensub/buried`. The group has a label,
/// a milestone and a board; `shown` and `hiddensib` hold milestone issues.
struct Tree {
    owner: TestSession,
    team: Value,
    inner: Value,
    hiddensub: Value,
    shown: Value,
    hiddensib: Value,
    deep: Value,
    label: Value,
    milestone: Value,
    board: Value,
    /// A member of `hiddensib` only.
    sibling_member: TestSession,
    sibling_member_name: String,
}

async fn tree(pool: &PgPool) -> Tree {
    let owner = signed_in(pool, false, false).await;
    let team = group(pool, &owner, "team", None).await;
    let inner = group(pool, &owner, "inner", Some(&team)).await;
    let hiddensub = group(pool, &owner, "hiddensub", Some(&team)).await;
    let shown = project(pool, &owner, &team, "shown").await;
    let hiddensib = project(pool, &owner, &team, "hiddensib").await;
    let deep = project(pool, &owner, &inner, "deep").await;
    project(pool, &owner, &hiddensub, "buried").await;
    let g = format!("/groups/{}", team["id"]);
    let label = post(
        pool,
        &owner,
        &format!("{g}/labels"),
        json!({"name":"teamlabel","color":"#336699"}),
    )
    .await;
    let milestone = post(
        pool,
        &owner,
        &format!("{g}/milestones"),
        json!({"title":"teamrelease"}),
    )
    .await;
    let board = post(
        pool,
        &owner,
        &format!("{g}/boards"),
        json!({"name":"teamboard"}),
    )
    .await;
    for (p, title) in [
        (&shown, "shown-issue"),
        (&hiddensib, "secret-issue"),
        (&hiddensib, "secret-issue-two"),
    ] {
        post(
            pool,
            &owner,
            &format!("/projects/{}/issues", p["id"]),
            json!({"title":title,"milestone_id":milestone["id"],"labels":["teamlabel"]}),
        )
        .await;
    }
    let sibling_member = signed_in(pool, false, false).await;
    grant(
        pool,
        &owner,
        format!("/projects/{}", hiddensib["id"]),
        &sibling_member,
        30,
    )
    .await;
    let sibling_member_name = sqlx::query_scalar!(
        r#"SELECT username::text AS "u!" FROM users WHERE id=$1"#,
        sibling_member.user_id
    )
    .fetch_one(pool)
    .await
    .unwrap();
    Tree {
        owner,
        team,
        inner,
        hiddensub,
        shown,
        hiddensib,
        deep,
        label,
        milestone,
        board,
        sibling_member,
        sibling_member_name,
    }
}

/// Every read a limited viewer of `team` gets 200 for.
fn limited_reads(t: &Tree) -> Vec<String> {
    let g = format!("/groups/{}", t.team["id"]);
    vec![
        g.clone(),
        "/groups/team".into(),
        format!("{g}/projects"),
        format!("{g}/projects?include_subgroups=true"),
        format!("{g}/subgroups"),
        format!("{g}/members"),
        format!("{g}/users"),
        format!("{g}/issues"),
        format!("{g}/issues_statistics"),
        format!("{g}/merge_requests"),
        format!("{g}/merge_requests_statistics"),
        format!("{g}/labels"),
        format!("{g}/milestones"),
        format!("{g}/milestones/{}", t.milestone["id"]),
        format!("{g}/boards"),
        format!("{g}/boards/{}", t.board["id"]),
        format!("{g}/boards/{}/lists", t.board["id"]),
    ]
}

/// Reads that stay hidden from limited viewers (settings, CI/CD, webhooks, registry).
fn hidden_reads(t: &Tree) -> Vec<String> {
    let g = format!("/groups/{}", t.team["id"]);
    vec![
        format!("{g}/runners"),
        format!("{g}/variables"),
        format!("{g}/hooks"),
        format!("{g}/signing_keys"),
        format!("/users?exclude_group_id={}", t.team["id"]),
    ]
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn project_member_sees_group_limited(pool: PgPool) {
    let t = tree(&pool).await;
    let developer = signed_in(&pool, false, false).await;
    let guest = signed_in(&pool, false, false).await;
    let outsider = signed_in(&pool, false, false).await;
    let shown = format!("/projects/{}", t.shown["id"]);
    grant(&pool, &t.owner, shown.clone(), &developer, 30).await;
    grant(&pool, &t.owner, shown.clone(), &guest, 10).await;
    let token = tokens::token_of(&pool, developer.user_id, &["read_api"], "live").await;
    let outsider_token = tokens::token_of(&pool, outsider.user_id, &["read_api"], "live").await;
    let g = format!("/groups/{}", t.team["id"]);

    // Anonymous, a signed-in non-member and a non-member's token: 404 everywhere.
    for path in limited_reads(&t).iter().chain(hidden_reads(&t).iter()) {
        for (s, tok) in [
            (None, None),
            (Some(&outsider), None),
            (None, Some(outsider_token.as_str())),
        ] {
            assert_eq!(get(&pool, path, s, tok).await.0, 404, "{path}");
        }
    }

    // Project-only Developer and Guest (sessions) and the Developer's `read_api` token.
    let mut seen = String::new();
    for (s, tok) in [
        (Some(&developer), None),
        (Some(&guest), None),
        (None, Some(token.as_str())),
    ] {
        for path in limited_reads(&t) {
            let (code, body) = get(&pool, &path, s, tok).await;
            assert_eq!(code, 200, "{path}: {body}");
            seen.push_str(&body);
        }
        for path in hidden_reads(&t) {
            assert_eq!(get(&pool, &path, s, tok).await.0, 404, "{path}");
        }
        let (_, body) = get(&pool, &g, s, tok).await;
        let group: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(group["access_level"], 0);
        assert_eq!(group["limited"], true);
        assert_eq!(group["full_path"], "team");
        // Only their own project; no subgroup holds anything of theirs.
        let (_, body) = get(&pool, &format!("{g}/projects"), s, tok).await;
        assert_eq!(names(&body), ["shown"]);
        let (_, body) = get(
            &pool,
            &format!("{g}/projects?include_subgroups=true"),
            s,
            tok,
        )
        .await;
        assert_eq!(names(&body), ["shown"]);
        let (_, body) = get(&pool, &format!("{g}/subgroups"), s, tok).await;
        assert_eq!(names(&body), Vec::<String>::new());
        // Group issues and counts cover the visible project only.
        let (_, body) = get(&pool, &format!("{g}/issues"), s, tok).await;
        assert_eq!(names(&body), ["shown-issue"]);
        let (_, body) = get(&pool, &format!("{g}/issues_statistics"), s, tok).await;
        let stats: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(stats["all"], 1, "{body}");
        let (_, body) = get(
            &pool,
            &format!("{g}/milestones/{}", t.milestone["id"]),
            s,
            tok,
        )
        .await;
        let milestone: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(milestone["open_issues_count"], 1);
        let (_, body) = get(&pool, &format!("{g}/labels"), s, tok).await;
        assert_eq!(names(&body), ["teamlabel"]);
        // Members: the group's direct members, read-only.
        let (_, body) = get(&pool, &format!("{g}/members"), s, tok).await;
        let members: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(members.as_array().unwrap().len(), 1);
        assert_eq!(members[0]["user_id"], t.owner.user_id);
    }
    // Board lists hold only visible issues.
    let lists: Value = serde_json::from_str(
        &get(
            &pool,
            &format!("{g}/boards/{}/lists", t.board["id"]),
            Some(&developer),
            None,
        )
        .await
        .1,
    )
    .unwrap();
    for list in lists.as_array().unwrap() {
        let (code, body) = get(
            &pool,
            &format!("{g}/boards/{}/lists/{}/issues", t.board["id"], list["id"]),
            Some(&developer),
            None,
        )
        .await;
        assert_eq!(code, 200);
        seen.push_str(&body);
    }

    // Nothing of the hidden sibling project, the hidden subgroup or their members leaks.
    for secret in [
        "hiddensib",
        "hiddensub",
        "buried",
        "secret-issue",
        "inner",
        t.sibling_member_name.as_str(),
    ] {
        assert!(!seen.contains(secret), "{secret} leaked");
    }
    let _ = &t.sibling_member;

    // Every change and every settings page: 404, or 403 for planning objects (visible
    // but not changeable, like a Guest).
    for (method, path, body, expected) in [
        ("PATCH", g.clone(), json!({"description":"x"}), 404),
        ("DELETE", g.clone(), json!({"confirm":"team"}), 404),
        ("POST", format!("{g}/transfer"), json!({}), 404),
        ("POST", format!("{g}/restore"), json!({}), 404),
        (
            "POST",
            format!("{g}/members"),
            json!({"user_id":outsider.user_id,"access_level":10}),
            404,
        ),
        (
            "PATCH",
            format!("{g}/members/{}", t.owner.user_id),
            json!({"access_level":10}),
            404,
        ),
        (
            "DELETE",
            format!("{g}/members/{}", t.owner.user_id),
            json!({}),
            404,
        ),
        (
            "POST",
            "/groups".into(),
            json!({"name":"x","path":"xsub","parent_id":t.team["id"]}),
            404,
        ),
        (
            "POST",
            "/projects".into(),
            json!({"name":"x","path":"xproj","namespace_id":t.team["namespace_id"],"visibility":"private"}),
            404,
        ),
        (
            "POST",
            format!("{g}/variables"),
            json!({"key":"K","value":"v"}),
            404,
        ),
        (
            "POST",
            format!("{g}/hooks"),
            json!({"url":"https://example.com/h","token":"secret-token"}),
            404,
        ),
        (
            "POST",
            format!("{g}/runners/reset_registration_token"),
            json!({}),
            404,
        ),
        (
            "POST",
            format!("{g}/labels"),
            json!({"name":"new","color":"#000000"}),
            403,
        ),
        (
            "PATCH",
            format!("{g}/labels/{}", t.label["id"]),
            json!({"name":"renamed"}),
            403,
        ),
        ("POST", format!("{g}/milestones"), json!({"title":"m"}), 403),
        ("POST", format!("{g}/boards"), json!({"name":"b"}), 403),
        (
            "DELETE",
            format!("{g}/boards/{}", t.board["id"]),
            json!({}),
            403,
        ),
    ] {
        assert_eq!(
            status(&pool, method, &path, &developer, body).await,
            expected,
            "{method} {path}"
        );
    }
    // The limited view never raises the project role either.
    let project: Value =
        serde_json::from_str(&get(&pool, &shown, Some(&guest), None).await.1).unwrap();
    assert_eq!(project["access_level"], 10);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn nested_project_member_sees_each_ancestor(pool: PgPool) {
    let t = tree(&pool).await;
    let deep_dev = signed_in(&pool, false, false).await;
    let sub_guest = signed_in(&pool, false, false).await;
    let group_guest = signed_in(&pool, false, false).await;
    grant(
        &pool,
        &t.owner,
        format!("/projects/{}", t.deep["id"]),
        &deep_dev,
        30,
    )
    .await;
    grant(
        &pool,
        &t.owner,
        format!("/groups/{}", t.inner["id"]),
        &sub_guest,
        10,
    )
    .await;
    grant(
        &pool,
        &t.owner,
        format!("/groups/{}", t.team["id"]),
        &group_guest,
        10,
    )
    .await;
    let g = format!("/groups/{}", t.team["id"]);

    // "Your groups" lists every group on the way to a membership, and nothing else.
    for (session, expected) in [
        (
            &deep_dev,
            vec![("team", 0, Some(true)), ("team/inner", 0, Some(true))],
        ),
        (
            &sub_guest,
            vec![("team", 0, Some(true)), ("team/inner", 10, None)],
        ),
    ] {
        let (code, body) = get(&pool, "/groups", Some(session), None).await;
        assert_eq!(code, 200);
        let list: Vec<Value> = serde_json::from_str(&body).unwrap();
        let mut seen: Vec<_> = list
            .iter()
            .map(|g| {
                (
                    g["full_path"].as_str().unwrap(),
                    g["access_level"].as_i64().unwrap(),
                    g.get("limited").and_then(Value::as_bool).filter(|l| *l),
                )
            })
            .collect();
        seen.sort_unstable();
        assert_eq!(seen, expected);
        // Paging covers both kinds without repeating any.
        let (_, first) = get(&pool, "/groups?per_page=1", Some(session), None).await;
        let first: Value = serde_json::from_str(&first).unwrap();
        let next = format!("/groups?per_page=1&cursor={}", first[0]["id"]);
        let (_, second) = get(&pool, &next, Some(session), None).await;
        let second: Value = serde_json::from_str(&second).unwrap();
        assert_eq!(second.as_array().unwrap().len(), 1);
        assert_ne!(first[0]["id"], second[0]["id"]);
    }
    let outsider = signed_in(&pool, false, false).await;
    assert_eq!(
        get(&pool, "/groups", Some(&outsider), None).await,
        (200, "[]".to_owned())
    );

    // The member of `team/inner/deep` sees `team` and `team/inner`, limited.
    for (path, full) in [
        (g.clone(), "team"),
        ("/groups/team%2Finner".into(), "team/inner"),
    ] {
        let (code, body) = get(&pool, &path, Some(&deep_dev), None).await;
        assert_eq!(code, 200, "{path}");
        let group: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(group["full_path"], full);
        assert_eq!(group["limited"], true);
        assert_eq!(group["access_level"], 0);
    }
    let (_, body) = get(&pool, &format!("{g}/subgroups"), Some(&deep_dev), None).await;
    assert_eq!(names(&body), ["inner"]);
    let sub: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(sub[0]["limited"], true);
    assert_eq!(sub[0]["access_level"], 0);
    let (_, body) = get(&pool, &format!("{g}/projects"), Some(&deep_dev), None).await;
    assert_eq!(names(&body), Vec::<String>::new());
    let (_, body) = get(
        &pool,
        &format!("{g}/projects?include_subgroups=true"),
        Some(&deep_dev),
        None,
    )
    .await;
    assert_eq!(names(&body), ["deep"]);
    let (_, body) = get(
        &pool,
        "/groups/team%2Finner/projects",
        Some(&deep_dev),
        None,
    )
    .await;
    assert_eq!(names(&body), ["deep"]);
    // The hidden sibling subgroup and its project stay hidden.
    for path in [
        format!("/groups/{}", t.hiddensub["id"]),
        "/groups/team%2Fhiddensub/projects".into(),
        format!("/projects/{}", t.hiddensib["id"]),
    ] {
        assert_eq!(
            get(&pool, &path, Some(&deep_dev), None).await.0,
            404,
            "{path}"
        );
    }

    // A Guest of the subgroup sees the parent limited and the subgroup as a member.
    let (_, body) = get(&pool, &g, Some(&sub_guest), None).await;
    let group: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(group["limited"], true);
    let (_, body) = get(&pool, &format!("{g}/subgroups"), Some(&sub_guest), None).await;
    let subs: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(names(&body), ["inner"]);
    assert_eq!(subs[0]["access_level"], 10);
    assert_eq!(subs[0]["limited"], false);
    assert_eq!(
        get(&pool, &format!("{g}/projects"), Some(&sub_guest), None)
            .await
            .1,
        "[]"
    );

    // A group Guest keeps full Guest access: every subgroup and project, never limited.
    let (_, body) = get(&pool, &g, Some(&group_guest), None).await;
    let group: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(group["access_level"], 10);
    assert_eq!(group["limited"], false);
    let (_, body) = get(&pool, &format!("{g}/subgroups"), Some(&group_guest), None).await;
    assert_eq!(names(&body), ["hiddensub", "inner"]);
    let (_, body) = get(
        &pool,
        &format!("{g}/projects?order_by=name"),
        Some(&group_guest),
        None,
    )
    .await;
    assert_eq!(names(&body), ["hiddensib", "shown"]);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn limited_visibility_follows_the_membership(pool: PgPool) {
    let t = tree(&pool).await;
    let member = signed_in(&pool, false, false).await;
    let shown_id = t.shown["id"].as_i64().unwrap();
    let shown = format!("/projects/{shown_id}");
    grant(&pool, &t.owner, shown.clone(), &member, 30).await;
    let g = format!("/groups/{}", t.team["id"]);
    let visible = |pool: PgPool, s: TestSession| {
        let g = g.clone();
        async move { get(&pool, &g, Some(&s), None).await.0 }
    };
    let clone = |s: &TestSession| TestSession {
        user_id: s.user_id,
        cookie: s.cookie.clone(),
        csrf: s.csrf.clone(),
    };
    assert_eq!(visible(pool.clone(), clone(&member)).await, 200);

    // An archived project still counts (its members still read it).
    sqlx::query!(
        "UPDATE projects SET archived_at=now() WHERE id=$1",
        shown_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(visible(pool.clone(), clone(&member)).await, 200);
    // A project pending deletion does not.
    sqlx::query!("UPDATE projects SET deleted_at=now() WHERE id=$1", shown_id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(visible(pool.clone(), clone(&member)).await, 404);
    sqlx::query!(
        "UPDATE projects SET deleted_at=NULL,archived_at=NULL WHERE id=$1",
        shown_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(visible(pool.clone(), clone(&member)).await, 200);

    // An expired membership does not count.
    sqlx::query!(
        "UPDATE members SET expires_at=now()-interval '1 minute' WHERE source_type='project' AND source_id=$1 AND user_id=$2",
        shown_id,
        member.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(visible(pool.clone(), clone(&member)).await, 404);
    sqlx::query!(
        "UPDATE members SET expires_at=NULL WHERE source_type='project' AND source_id=$1 AND user_id=$2",
        shown_id,
        member.user_id
    )
    .execute(&pool)
    .await
    .unwrap();

    // Removed from the project: the group is hidden on the very next request.
    assert_eq!(
        status(
            &pool,
            "DELETE",
            &format!("{shown}/members/{}", member.user_id),
            &t.owner,
            json!({})
        )
        .await,
        204
    );
    assert_eq!(visible(pool.clone(), clone(&member)).await, 404);
    assert_eq!(
        get(&pool, &format!("{g}/members"), Some(&member), None)
            .await
            .0,
        404
    );

    // A blocked user gets nothing.
    grant(&pool, &t.owner, shown.clone(), &member, 30).await;
    assert_eq!(visible(pool.clone(), clone(&member)).await, 200);
    sqlx::query!(
        "UPDATE users SET state='blocked' WHERE id=$1",
        member.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_ne!(visible(pool.clone(), clone(&member)).await, 200);

    // Bot users (project and deploy tokens) gain nothing from their project membership.
    let bot = sqlx::query_scalar!(
        "INSERT INTO users(username,email,name,is_bot,state) VALUES('bot_limited','bot_limited@bots.invalid','bot',true,'active') RETURNING id"
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO members(user_id,source_type,source_id,access_level) VALUES($1,'project',$2,30)",
        bot,
        shown_id
    )
    .execute(&pool)
    .await
    .unwrap();
    let row = bigit_db::namespaces::group(
        &pool,
        bot,
        bigit_db::namespaces::Lookup::Id(t.team["id"].as_i64().unwrap()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!((row.level, row.limited), (0, false));
}

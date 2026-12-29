use super::*;
use bigit_db::namespaces as ns;

async fn get(pool: &PgPool, session: &TestSession, path: &str) -> Value {
    ok(request(pool, "GET", path, Some(session), None, Value::Null).await).await
}

async fn status(pool: &PgPool, session: Option<&TestSession>, path: &str) -> u16 {
    request(pool, "GET", path, session, None, Value::Null)
        .await
        .status()
        .as_u16()
}

fn names(list: &Value) -> Vec<&str> {
    let items = list.as_array().unwrap();
    items.iter().map(|p| p["name"].as_str().unwrap()).collect()
}

/// A session of an account with a personal namespace, as invited people have.
async fn someone(pool: &PgPool, username: &str) -> (TestSession, i64) {
    let session = signed_in(pool, false, true).await;
    sqlx::query!(
        "UPDATE users SET username=$2::text::citext WHERE id=$1",
        session.user_id,
        username
    )
    .execute(pool)
    .await
    .unwrap();
    let id = sqlx::query_scalar!(
        "INSERT INTO namespaces(kind,path,full_path,owner_user_id,depth)
        VALUES('user',$2::text::citext,$2::text::citext,$1,1) RETURNING id",
        session.user_id,
        username
    )
    .fetch_one(pool)
    .await
    .unwrap();
    (session, id)
}

async fn new_project(
    pool: &PgPool,
    session: &TestSession,
    name: &str,
    namespace: &Value,
    visibility: &str,
) -> Response {
    let body = json!({"name":name,"path":name,"namespace_id":namespace,"visibility":visibility});
    request(pool, "POST", "/projects", Some(session), None, body).await
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn personal_projects(pool: PgPool) {
    let (ada, own) = someone(&pool, "ada").await;
    let (bob, bobs) = someone(&pool, "bob").await;
    let account = get(&pool, &ada, "/user").await;
    assert_eq!(account["namespace_id"], own);

    let created =
        ok(new_project(&pool, &ada, "notes", &account["namespace_id"], "private").await).await;
    assert_eq!(created["full_path"], "ada/notes");
    assert_eq!(created["access_level"], 50);
    let url = format!("/projects/{}", created["id"]);
    // Nobody creates projects for somebody else, and theirs stay hidden.
    assert_eq!(
        new_project(&pool, &bob, "x", &json!(own), "private")
            .await
            .status(),
        404
    );
    assert_eq!(status(&pool, Some(&bob), &url).await, 404);

    let team = ok(request(
        &pool,
        "POST",
        "/groups",
        Some(&ada),
        None,
        json!({"name":"Team","path":"team"}),
    )
    .await)
    .await;
    let app = ok(new_project(&pool, &ada, "app", &team["namespace_id"], "private").await).await;
    ok(new_project(&pool, &bob, "wiki", &json!(bobs), "internal").await).await;

    // The tabs of the project list, and their counts.
    for (query, expected) in [
        ("", vec!["notes", "app", "wiki"]),
        ("?personal=true&archived=false", vec!["notes"]),
        ("?membership=true&archived=false", vec!["notes", "app"]),
        ("?membership=true&archived=true", vec![]),
        ("?search=TEAM%2Fa", vec!["app"]),
        ("?personal=true&search=app", vec![]),
    ] {
        let list = get(&pool, &ada, &format!("/projects{query}")).await;
        assert_eq!(names(&list), expected, "{query}");
    }
    assert_eq!(status(&pool, Some(&ada), "/projects?search=").await, 400);
    let page = request(
        &pool,
        "GET",
        "/projects?membership=true&per_page=1",
        Some(&ada),
        None,
        Value::Null,
    )
    .await;
    assert!(
        page.headers()["link"]
            .to_str()
            .unwrap()
            .contains("?membership=true&per_page=1&cursor=")
    );
    let counts = get(&pool, &ada, "/projects/counts").await;
    assert_eq!(
        counts,
        json!({"all":3,"personal":1,"member":2,"inactive":0})
    );
    assert_eq!(status(&pool, None, "/projects/counts").await, 404);

    // Settings work without a group; the namespace's person always stays its Owner.
    let grant = json!({"user_id":bob.user_id,"access_level":50});
    ok(request(
        &pool,
        "POST",
        &format!("{url}/members"),
        Some(&ada),
        None,
        grant,
    )
    .await)
    .await;
    let member = format!("{url}/members/{}", ada.user_id);
    for (method, body) in [
        ("PATCH", json!({"access_level":10})),
        ("DELETE", Value::Null),
    ] {
        let result = request(&pool, method, &member, Some(&bob), None, body).await;
        assert_eq!(result.status(), 404, "{method}");
    }
    let renamed = ok(request(
        &pool,
        "PATCH",
        &url,
        Some(&ada),
        None,
        json!({"path":"journal"}),
    )
    .await)
    .await;
    assert_eq!(renamed["full_path"], "ada/journal");
    ok(request(
        &pool,
        "POST",
        &format!("{url}/archive"),
        Some(&ada),
        None,
        Value::Null,
    )
    .await)
    .await;
    let counts = get(&pool, &ada, "/projects/counts").await;
    assert_eq!(
        (&counts["personal"], &counts["inactive"]),
        (&json!(0), &json!(1))
    );
    ok(request(
        &pool,
        "POST",
        &format!("{url}/unarchive"),
        Some(&ada),
        None,
        Value::Null,
    )
    .await)
    .await;

    // Transfers: into one's own namespace, never into somebody else's.
    let app = format!("/projects/{}/transfer", app["id"]);
    let to = |id: i64| json!({ "namespace_id": id });
    let refused = request(&pool, "POST", &app, Some(&ada), None, to(bobs)).await;
    assert_eq!(refused.status(), 404);
    sqlx::query!(
        "DELETE FROM members WHERE source_type='project' AND user_id=$1 AND source_id<>$2",
        ada.user_id,
        created["id"].as_i64().unwrap()
    )
    .execute(&pool)
    .await
    .unwrap();
    let moved = ok(request(&pool, "POST", &app, Some(&ada), None, to(own)).await).await;
    assert_eq!(moved["full_path"], "ada/app");
    let after = get(&pool, &ada, &format!("/projects/{}", moved["id"])).await;
    assert_eq!(after["access_level"], 50);
}

/// Deleted personal projects do not stand in the way of deleting their owner.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn deleting_a_user_keeps_deleted_personal_projects(pool: PgPool) {
    let admin = signed_in(&pool, true, true).await;
    let (ada, own) = someone(&pool, "ada").await;
    let project = ok(new_project(&pool, &ada, "notes", &json!(own), "private").await).await;
    let user = format!("/admin/users/{}", ada.user_id);
    let refused = request(
        &pool,
        "DELETE",
        &user,
        Some(&admin),
        None,
        json!({"confirm":"ada"}),
    )
    .await;
    assert_eq!(refused.status(), 409);
    let url = format!("/projects/{}", project["id"]);
    let deleted = request(&pool, "DELETE", &url, Some(&ada), None, Value::Null).await;
    assert_eq!(deleted.status(), 204);
    let gone = request(
        &pool,
        "DELETE",
        &user,
        Some(&admin),
        None,
        json!({"confirm":"ada"}),
    )
    .await;
    assert_eq!(gone.status(), 204);
    let path = sqlx::query_scalar!(
        r#"SELECT full_path::text AS "p!" FROM projects WHERE id=$1"#,
        project["id"].as_i64().unwrap()
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(path, format!("ghost/notes-{}", project["id"]));
}

async fn event(pool: &PgPool, actor: i64, project: i64, what: (&str, &str, i64), data: Value) {
    let mut db = pool.acquire().await.unwrap();
    bigit_db::issues::event(&mut db, actor, project, what.0, what.1, what.2, data)
        .await
        .unwrap();
}

/// A profile shows exactly what the viewer could open themselves.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn profiles_show_only_what_the_viewer_can_read(pool: PgPool) {
    let (ada, own) = someone(&pool, "ada").await;
    let (guest, _) = someone(&pool, "guest").await;
    let (outsider, _) = someone(&pool, "outsider").await;
    let u = ada.user_id;
    let team = ns::create_group(&pool, u, None, "Team".into(), "team")
        .await
        .unwrap();
    let group = team.id;
    let secret = ns::create_project(&pool, u, team, "Secret".into(), "secret", "private".into())
        .await
        .unwrap()
        .id;
    let open = ok(new_project(&pool, &ada, "open", &json!(own), "internal").await).await["id"]
        .as_i64()
        .unwrap();
    ns::add_member(&pool, u, "group", group, guest.user_id, 10)
        .await
        .unwrap()
        .unwrap();

    let issue = async |project: i64, title: &str, confidential: bool| {
        let body = json!({"title":title,"confidential":confidential});
        let made = request(
            &pool,
            "POST",
            &format!("/projects/{project}/issues"),
            Some(&ada),
            None,
            body,
        )
        .await;
        ok(made).await
    };
    issue(secret, "Plan", false).await;
    let hidden = issue(secret, "Breach", true).await;
    let note = format!("/projects/{secret}/issues/{}/notes", hidden["iid"]);
    let made = request(
        &pool,
        "POST",
        &note,
        Some(&ada),
        None,
        json!({"body":"Oh no"}),
    )
    .await;
    assert!(made.status().is_success(), "{}", made.status());
    issue(open, "Welcome", false).await;
    let sha = "ab".repeat(20);
    let updates = json!({"updates":[
        {"old_sha":"0".repeat(40),"new_sha":sha,"ref_name":"refs/heads/feat/x"},
        {"old_sha":sha,"new_sha":"0".repeat(40),"ref_name":"refs/tags/v1"}]});
    event(
        &pool,
        u,
        secret,
        ("push", "project", secret),
        updates.clone(),
    )
    .await;
    event(&pool, u, open, ("push", "project", open), updates).await;
    event(
        &pool,
        u,
        open,
        ("pushed", "registry_repository", 1),
        json!({"tag":"latest"}),
    )
    .await;

    for path in ["", "/calendar", "/events", "/projects", "/groups"] {
        let url = format!("/users/ada{path}");
        assert_eq!(status(&pool, None, &url).await, 404, "{url}");
        assert_eq!(status(&pool, Some(&outsider), &url).await, 200, "{url}");
        for nobody in ["nobody", "ghost"] {
            let url = format!("/users/{nobody}{path}");
            assert_eq!(status(&pool, Some(&ada), &url).await, 404, "{url}");
        }
    }
    let profile = get(&pool, &outsider, "/users/ADA").await;
    assert_eq!(
        (&profile["id"], &profile["username"]),
        (&json!(u), &json!("ada"))
    );
    assert!(profile.get("email").is_none());

    // (viewer, titles and pushes newest first, contributed projects, groups)
    let cases = [
        (
            &ada,
            vec!["push", "push", "Welcome", "Breach", "Breach", "Plan"],
            vec!["Secret", "open"],
            vec!["Team"],
        ),
        (
            &guest,
            vec!["push", "Welcome", "Plan"],
            vec!["Secret", "open"],
            vec!["Team"],
        ),
        (&outsider, vec!["push", "Welcome"], vec!["open"], vec![]),
    ];
    for (viewer, titles, contributed, groups) in cases {
        let events = get(&pool, viewer, "/users/ada/events").await;
        let seen: Vec<&str> = events
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["title"].as_str().unwrap_or("push"))
            .collect();
        assert_eq!(seen, titles);
        let calendar = get(&pool, viewer, "/users/ada/calendar").await;
        assert_eq!(calendar["total"], titles.len());
        assert_eq!(calendar["days"].as_array().unwrap().len(), 1);
        let list = get(&pool, viewer, "/users/ada/projects?contributed=true").await;
        assert_eq!(names(&list), contributed);
        assert_eq!(
            names(&get(&pool, viewer, "/users/ada/projects").await),
            ["open"]
        );
        assert_eq!(
            names(&get(&pool, viewer, "/users/ada/groups").await),
            groups
        );
    }

    let events = get(&pool, &outsider, "/users/ada/events").await;
    let push = &events[0];
    assert_eq!(
        (&push["action"], &push["target_type"]),
        (&json!("pushed"), &json!("push"))
    );
    assert_eq!(push["refs"][0]["name"], "feat/x");
    assert_eq!(push["refs"][0]["change"], "created");
    assert_eq!(
        (&push["refs"][1]["kind"], &push["refs"][1]["change"]),
        (&json!("tag"), &json!("removed"))
    );
    assert_eq!(events[1]["action"], "opened");

    // Pages continue where the last one ended.
    let first = request(
        &pool,
        "GET",
        "/users/ada/events?per_page=1",
        Some(&outsider),
        None,
        Value::Null,
    )
    .await;
    let cursor = first.headers()["x-next-cursor"]
        .to_str()
        .unwrap()
        .to_owned();
    let rest = get(
        &pool,
        &outsider,
        &format!("/users/ada/events?cursor={cursor}"),
    )
    .await;
    assert_eq!(rest[0]["title"], "Welcome");
    assert_eq!(rest.as_array().unwrap().len(), 1);

    // Snippets of one author.
    let mut db = pool.acquire().await.unwrap();
    for (author, title) in [(u, "Mine"), (guest.user_id, "Other")] {
        bigit_db::snippets::create(&mut db, None, author, title, "", "internal")
            .await
            .unwrap();
    }
    drop(db);
    let list = get(&pool, &outsider, &format!("/snippets/all?author_id={u}")).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["title"], "Mine");
}

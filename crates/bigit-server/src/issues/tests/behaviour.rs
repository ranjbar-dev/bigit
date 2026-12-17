use super::*;

fn titles(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|i| i["title"].as_str().unwrap().to_owned())
        .collect()
}

async fn system_notes(pool: &PgPool, w: &World, s: &TestSession, iid: i64) -> Vec<String> {
    let list = ok(
        pool,
        "GET",
        &format!("{}/issues/{iid}/discussions?per_page=100", w.base),
        s,
        Value::Null,
    )
    .await;
    list.as_array()
        .unwrap()
        .iter()
        .flat_map(|d| d["notes"].as_array().unwrap().clone())
        .filter(|n| n["system"] == true)
        .map(|n| n["body"].as_str().unwrap().to_owned())
        .collect()
}

async fn label(pool: &PgPool, w: &World, owner: &str, name: &str) -> Value {
    ok(
        pool,
        "POST",
        &format!("{owner}/labels"),
        &w.owner,
        json!({"name":name,"color":"#ABC"}),
    )
    .await
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn scoped_labels_are_exclusive_and_inherited(pool: PgPool) {
    let w = world(&pool).await;
    let group = format!("/groups/{}", w.group_id);
    let high = label(&pool, &w, &group, "priority::high").await;
    assert_eq!(high["color"], "#aabbcc");
    assert_eq!(high["group_id"], w.group_id);
    label(&pool, &w, &w.base, "priority::low").await;
    label(&pool, &w, &w.base, "bug").await;
    // Inherited group labels are listed for the project.
    let listed = ok(
        &pool,
        "GET",
        &format!("{}/labels", w.base),
        &w.guest,
        Value::Null,
    )
    .await;
    assert_eq!(listed.as_array().unwrap().len(), 3);
    // Two labels of one scope at creation: the last wins.
    let issue = new_issue(
        &pool,
        &w,
        &w.reporter,
        json!({"title":"Crash","labels":["bug","priority::high","priority::low"]}),
    )
    .await;
    let names: Vec<&str> = issue["labels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["bug", "priority::low"]);
    let path = format!("{}/issues/1", w.base);
    let updated = ok(
        &pool,
        "PATCH",
        &path,
        &w.reporter,
        json!({"add_labels":["priority::high"]}),
    )
    .await;
    let names: Vec<&str> = updated["labels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["bug", "priority::high"]);
    assert_eq!(
        system_notes(&pool, &w, &w.reporter, 1).await,
        ["added ~priority::high label and removed ~priority::low label"]
    );
    // Unknown labels and mixing replace with add are rejected.
    for body in [
        json!({"add_labels":["missing"]}),
        json!({"labels":["bug"],"add_labels":["bug"]}),
    ] {
        assert_eq!(
            call(&pool, "PATCH", &path, Some(&w.reporter), body).await.0,
            400
        );
    }
    // Duplicate label names in one owner conflict; group labels are managed via the group.
    assert_eq!(
        call(
            &pool,
            "POST",
            &format!("{}/labels", w.base),
            Some(&w.owner),
            json!({"name":"bug","color":"#fff"})
        )
        .await
        .0,
        409
    );
    assert_eq!(
        call(
            &pool,
            "DELETE",
            &format!("{}/labels/{}", w.base, high["id"]),
            Some(&w.owner),
            Value::Null
        )
        .await
        .0,
        404
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn updates_record_system_notes_events_and_todos(pool: PgPool) {
    let w = world(&pool).await;
    let milestone = ok(
        &pool,
        "POST",
        &format!("{}/milestones", w.base),
        &w.owner,
        json!({"title":"v1.0","due_date":"2026-12-31"}),
    )
    .await;
    label(&pool, &w, &w.base, "bug").await;
    new_issue(
        &pool,
        &w,
        &w.reporter,
        json!({"title":"Original","description":"Hello"}),
    )
    .await;
    let path = format!("{}/issues/1", w.base);
    let issue = ok(
        &pool,
        "PATCH",
        &path,
        &w.reporter,
        json!({
            "title":"Renamed *now*","description":"Changed","state_event":"close","confidential":true,
            "labels":["bug"],"milestone_id":milestone["id"],"assignee_ids":[w.developer.user_id,w.guest.user_id],
            "due_date":"2027-01-02"
        }),
    )
    .await;
    assert_eq!(issue["state"], "closed");
    assert_eq!(issue["closed_by"]["id"], w.reporter.user_id);
    assert_eq!(issue["milestone"]["title"], "v1.0");
    assert_eq!(issue["assignees"].as_array().unwrap().len(), 2);
    assert!(
        issue["description_html"]
            .as_str()
            .unwrap()
            .contains("<p>Changed</p>")
    );
    let notes = system_notes(&pool, &w, &w.reporter, 1).await;
    for expected in [
        "changed title from **Original** to **Renamed \\*now\\***",
        "changed the description",
        "closed",
        "made the issue confidential",
        "changed milestone to %\"v1\\.0\"",
        "changed due date to 2027-01-02",
        "added ~bug label",
    ] {
        assert!(
            notes.iter().any(|n| n == expected),
            "{expected} in {notes:?}"
        );
    }
    assert!(notes.iter().any(|n| n.starts_with("assigned to @")));
    // A no-op update adds nothing.
    let before = notes.len();
    ok(
        &pool,
        "PATCH",
        &path,
        &w.reporter,
        json!({"title":"Renamed *now*","labels":["bug"]}),
    )
    .await;
    assert_eq!(system_notes(&pool, &w, &w.reporter, 1).await.len(), before);
    // Reopen and remove metadata.
    ok(
        &pool,
        "PATCH",
        &path,
        &w.reporter,
        json!({"state_event":"reopen","milestone_id":0,"due_date":"","assignee_ids":[]}),
    )
    .await;
    let notes = system_notes(&pool, &w, &w.reporter, 1).await;
    for expected in ["reopened", "removed milestone", "removed due date"] {
        assert!(notes.iter().any(|n| n == expected), "{expected}");
    }
    assert!(notes.iter().any(|n| n.starts_with("unassigned @")));
    let events: Vec<String> = sqlx::query_scalar!(
        "SELECT action FROM events WHERE project_id=$1 ORDER BY id",
        w.project_id
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(events, ["created", "closed", "reopened"]);
    // Both assignees got an "assigned" to-do; the actor got none. The guest, no longer
    // assigned to the confidential issue, cannot see theirs any more.
    let todos = ok(&pool, "GET", "/todos", &w.developer, Value::Null).await;
    assert_eq!(todos[0]["action_name"], "assigned");
    assert_eq!(todos[0]["target"]["iid"], 1);
    let rows: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "c!" FROM todos WHERE user_id=$1 AND action='assigned'"#,
        w.guest.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(rows, 1);
    assert_eq!(
        ok(&pool, "GET", "/todos", &w.guest, Value::Null).await,
        json!([])
    );
    ok(
        &pool,
        "PATCH",
        &path,
        &w.reporter,
        json!({"confidential":false}),
    )
    .await;
    assert_eq!(
        ok(&pool, "GET", "/todos", &w.guest, Value::Null).await[0]["action_name"],
        "assigned"
    );
    assert_eq!(
        ok(&pool, "GET", "/todos", &w.reporter, Value::Null).await,
        json!([])
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn mentions_create_todos_only_for_readers(pool: PgPool) {
    let w = world(&pool).await;
    let user = |s: &TestSession| {
        let pool = pool.clone();
        let id = s.user_id;
        async move {
            sqlx::query_scalar!(
                r#"SELECT username::text AS "u!" FROM users WHERE id=$1"#,
                id
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let (dev, guest, outsider) = (
        user(&w.developer).await,
        user(&w.guest).await,
        user(&w.outsider).await,
    );
    new_issue(
        &pool,
        &w,
        &w.reporter,
        json!({"title":"Open","description":format!("@{dev} please, cc @{outsider} `@{guest}`")}),
    )
    .await;
    let todos = ok(&pool, "GET", "/todos", &w.developer, Value::Null).await;
    assert_eq!(todos[0]["action_name"], "directly_addressed");
    for s in [&w.outsider, &w.guest] {
        assert_eq!(ok(&pool, "GET", "/todos", s, Value::Null).await, json!([]));
    }
    // A confidential issue does not notify a mentioned guest, who cannot read it.
    new_issue(
        &pool,
        &w,
        &w.reporter,
        json!({"title":"Secret","confidential":true}),
    )
    .await;
    ok(
        &pool,
        "POST",
        &format!("{}/issues/2/notes", w.base),
        &w.reporter,
        json!({"body":format!("hey @{guest} and @{dev}")}),
    )
    .await;
    assert_eq!(
        ok(&pool, "GET", "/todos", &w.guest, Value::Null).await,
        json!([])
    );
    let dev_todos = ok(&pool, "GET", "/todos", &w.developer, Value::Null).await;
    assert_eq!(dev_todos[0]["action_name"], "mentioned");
    assert!(dev_todos[0]["note_id"].is_i64());
    // Editing a note notifies only newly mentioned users.
    let note = dev_todos[0]["note_id"].as_i64().unwrap();
    ok(
        &pool,
        "POST",
        "/todos/mark_all_done",
        &w.developer,
        Value::Null,
    )
    .await;
    ok(
        &pool,
        "PATCH",
        &format!("{}/issues/2/notes/{note}", w.base),
        &w.reporter,
        json!({"body":format!("hey @{dev}!")}),
    )
    .await;
    assert_eq!(
        ok(&pool, "GET", "/todos", &w.developer, Value::Null).await,
        json!([])
    );
    // Commenting resolves the commenter's own pending to-dos on the issue.
    ok(
        &pool,
        "POST",
        &format!("{}/issues/1/notes", w.base),
        &w.owner,
        json!({"body":format!("@{dev} ping")}),
    )
    .await;
    assert_eq!(
        ok(&pool, "GET", "/todos", &w.developer, Value::Null)
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    ok(
        &pool,
        "POST",
        &format!("{}/issues/1/notes", w.base),
        &w.developer,
        json!({"body":"on it"}),
    )
    .await;
    assert_eq!(
        ok(&pool, "GET", "/todos", &w.developer, Value::Null).await,
        json!([])
    );
    assert_eq!(
        ok(&pool, "GET", "/todos?state=done", &w.developer, Value::Null)
            .await
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn confidential_issues_stay_hidden(pool: PgPool) {
    let w = world(&pool).await;
    new_issue(&pool, &w, &w.reporter, json!({"title":"Public"})).await;
    new_issue(
        &pool,
        &w,
        &w.reporter,
        json!({"title":"Secret plan","confidential":true,"description":"see #1"}),
    )
    .await;
    new_issue(
        &pool,
        &w,
        &w.guest,
        json!({"title":"My report","confidential":true}),
    )
    .await;
    let m = ok(
        &pool,
        "POST",
        &format!("{}/milestones", w.base),
        &w.owner,
        json!({"title":"M"}),
    )
    .await;
    for iid in [1, 2, 3] {
        ok(
            &pool,
            "PATCH",
            &format!("{}/issues/{iid}", w.base),
            &w.reporter,
            json!({"milestone_id":m["id"]}),
        )
        .await;
    }
    let list = ok(
        &pool,
        "GET",
        &format!("{}/issues", w.base),
        &w.guest,
        Value::Null,
    )
    .await;
    assert_eq!(titles(&list), ["My report", "Public"]);
    let all = ok(
        &pool,
        "GET",
        &format!("{}/issues", w.base),
        &w.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(all.as_array().unwrap().len(), 3);
    let stats = ok(
        &pool,
        "GET",
        &format!("{}/issues_statistics", w.base),
        &w.guest,
        Value::Null,
    )
    .await;
    assert_eq!(stats, json!({"all":2,"opened":2,"closed":0}));
    let milestone = ok(
        &pool,
        "GET",
        &format!("{}/milestones/{}", w.base, m["id"]),
        &w.guest,
        Value::Null,
    )
    .await;
    assert_eq!(milestone["open_issues_count"], 2);
    let milestone = ok(
        &pool,
        "GET",
        &format!("{}/milestones/{}", w.base, m["id"]),
        &w.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(milestone["open_issues_count"], 3);
    let secret = format!("{}/issues/2", w.base);
    for suffix in ["", "/discussions", "/reactions"] {
        assert_eq!(
            call(
                &pool,
                "GET",
                &format!("{secret}{suffix}"),
                Some(&w.guest),
                Value::Null
            )
            .await
            .0,
            404
        );
    }
    for (method, suffix, body) in [
        ("POST", "/notes", json!({"body":"x"})),
        ("POST", "/reactions", json!({"name":"tada"})),
        ("PATCH", "", json!({"title":"x"})),
    ] {
        assert_eq!(
            call(
                &pool,
                method,
                &format!("{secret}{suffix}"),
                Some(&w.guest),
                body
            )
            .await
            .0,
            404
        );
    }
    // The cross-reference from the confidential issue is visible only to its readers.
    let mention = "mentioned in issue #2".to_string();
    assert!(
        system_notes(&pool, &w, &w.reporter, 1)
            .await
            .contains(&mention)
    );
    let seen_by_guest = system_notes(&pool, &w, &w.guest, 1).await;
    assert!(!seen_by_guest.contains(&mention) && !seen_by_guest.is_empty());
    // The guest author sees their own confidential issue; assignment grants access.
    ok(
        &pool,
        "GET",
        &format!("{}/issues/3", w.base),
        &w.guest,
        Value::Null,
    )
    .await;
    ok(
        &pool,
        "PATCH",
        &secret,
        &w.reporter,
        json!({"assignee_ids":[w.guest.user_id]}),
    )
    .await;
    ok(&pool, "GET", &secret, &w.guest, Value::Null).await;
    let todos = ok(&pool, "GET", "/todos", &w.guest, Value::Null).await;
    assert_eq!(todos[0]["target"]["title"], "Secret plan");
    // Unassigning hides the issue and its to-do again.
    ok(
        &pool,
        "PATCH",
        &secret,
        &w.reporter,
        json!({"assignee_ids":[]}),
    )
    .await;
    assert_eq!(
        call(&pool, "GET", &secret, Some(&w.guest), Value::Null)
            .await
            .0,
        404
    );
    assert_eq!(
        ok(&pool, "GET", "/todos", &w.guest, Value::Null).await,
        json!([])
    );
    assert!(
        !ok(
            &pool,
            "GET",
            &format!("{}/issues?search=plan", w.base),
            &w.guest,
            Value::Null
        )
        .await
        .to_string()
        .contains("Secret")
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn cross_project_references_respect_permissions(pool: PgPool) {
    let w = world(&pool).await;
    // A second project the guest cannot read.
    let other_group = ns::create_group(&pool, w.owner.user_id, None, "Ops".into(), "ops")
        .await
        .unwrap();
    let other = ns::create_project(
        &pool,
        w.owner.user_id,
        other_group,
        "Infra".into(),
        "infra",
        "private".into(),
    )
    .await
    .unwrap();
    ok(
        &pool,
        "POST",
        &format!("/projects/{}/issues", other.id),
        &w.owner,
        json!({"title":"Hidden target"}),
    )
    .await;
    new_issue(&pool, &w, &w.owner, json!({"title":"Local"})).await;
    // The guest cannot reference into a project they cannot read.
    new_issue(
        &pool,
        &w,
        &w.guest,
        json!({"title":"From guest","description":"ops/infra#1 and #1"}),
    )
    .await;
    let target = format!("/projects/{}/issues/1/discussions", other.id);
    assert_eq!(
        ok(&pool, "GET", &target, &w.owner, Value::Null).await,
        json!([])
    );
    assert_eq!(
        system_notes(&pool, &w, &w.owner, 1).await,
        ["mentioned in issue #2"]
    );
    // The owner can, and the note names the source project; repeated mentions add nothing.
    for _ in 0..2 {
        ok(
            &pool,
            "POST",
            &format!("{}/issues/1/notes", w.base),
            &w.owner,
            json!({"body":"relates to ops/infra#1"}),
        )
        .await;
    }
    let notes = ok(&pool, "GET", &target, &w.owner, Value::Null).await;
    assert_eq!(notes.as_array().unwrap().len(), 1);
    assert_eq!(
        notes[0]["notes"][0]["body"],
        "mentioned in issue team/app#1"
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn filters_sorting_and_pages(pool: PgPool) {
    let w = world(&pool).await;
    label(&pool, &w, &w.base, "bug").await;
    label(&pool, &w, &w.base, "ui").await;
    let m = ok(
        &pool,
        "POST",
        &format!("{}/milestones", w.base),
        &w.owner,
        json!({"title":"v2"}),
    )
    .await;
    new_issue(
        &pool,
        &w,
        &w.reporter,
        json!({"title":"Alpha crash","labels":["bug","ui"],"milestone_id":m["id"]}),
    )
    .await;
    new_issue(
        &pool,
        &w,
        &w.reporter,
        json!({"title":"Beta 100% done","labels":["bug"],"assignee_ids":[w.developer.user_id]}),
    )
    .await;
    new_issue(
        &pool,
        &w,
        &w.guest,
        json!({"title":"Gamma","description":"crash on start"}),
    )
    .await;
    new_issue(&pool, &w, &w.guest, json!({"title":"Delta"})).await;
    ok(
        &pool,
        "PATCH",
        &format!("{}/issues/4", w.base),
        &w.reporter,
        json!({"state_event":"close"}),
    )
    .await;
    let get = |query: &str| {
        let pool = pool.clone();
        let path = format!("{}/issues?{query}", w.base);
        let s = TestSession {
            cookie: w.guest.cookie.clone(),
            csrf: w.guest.csrf.clone(),
            user_id: w.guest.user_id,
        };
        async move { titles(&ok(&pool, "GET", &path, &s, Value::Null).await) }
    };
    assert_eq!(
        get("").await,
        ["Delta", "Gamma", "Beta 100% done", "Alpha crash"]
    );
    assert_eq!(
        get("sort=asc&state=opened").await,
        ["Alpha crash", "Beta 100% done", "Gamma"]
    );
    assert_eq!(get("state=closed").await, ["Delta"]);
    assert_eq!(get("labels=bug,ui").await, ["Alpha crash"]);
    assert_eq!(get("labels=bug").await, ["Beta 100% done", "Alpha crash"]);
    assert_eq!(get("labels=None").await, ["Delta", "Gamma"]);
    assert_eq!(get("labels=Any").await, ["Beta 100% done", "Alpha crash"]);
    assert_eq!(get("milestone=v2").await, ["Alpha crash"]);
    assert_eq!(get("milestone=None").await.len(), 3);
    assert_eq!(
        get(&format!("assignee_id={}", w.developer.user_id)).await,
        ["Beta 100% done"]
    );
    assert_eq!(get("assignee_id=None").await.len(), 3);
    assert_eq!(
        get(&format!("author_id={}", w.guest.user_id)).await,
        ["Delta", "Gamma"]
    );
    assert_eq!(
        get("author_username=nobody-here").await,
        Vec::<String>::new()
    );
    assert_eq!(get("search=crash").await, ["Gamma", "Alpha crash"]);
    assert_eq!(get("search=100%25").await, ["Beta 100% done"]);
    assert_eq!(get("search=%25").await, ["Beta 100% done"]);
    // Recently updated first.
    ok(
        &pool,
        "PATCH",
        &format!("{}/issues/2", w.base),
        &w.reporter,
        json!({"title":"Beta 100% done!"}),
    )
    .await;
    assert_eq!(get("order_by=updated_at").await[0], "Beta 100% done!");
    // Keyset pages keep filters in the Link header and never repeat or skip.
    for order in ["", "&order_by=updated_at", "&order_by=updated_at&sort=asc"] {
        let mut path = format!("{}/issues?per_page=1{order}", w.base);
        let mut seen = Vec::new();
        loop {
            let response = request(&pool, "GET", &path, Some(&w.guest), None, Value::Null).await;
            let next = response
                .headers()
                .get("link")
                .map(|l| l.to_str().unwrap().to_owned());
            let (_, page) = body(response).await;
            seen.extend(titles(&page));
            let Some(link) = next else { break };
            assert!(
                link.contains("per_page=1")
                    && (order.is_empty() || link.contains("order_by=updated_at"))
            );
            path = link
                .trim_start_matches("</api/v1")
                .split('>')
                .next()
                .unwrap()
                .to_owned();
        }
        let mut unique = seen.clone();
        unique.sort();
        unique.dedup();
        assert_eq!((seen.len(), unique.len()), (4, 4), "{order}");
    }
    let stats = ok(
        &pool,
        "GET",
        &format!("{}/issues_statistics?labels=bug", w.base),
        &w.guest,
        Value::Null,
    )
    .await;
    assert_eq!(stats, json!({"all":2,"opened":2,"closed":0}));
    for bad in [
        "state=open",
        "order_by=title",
        "labels=a,,b",
        "assignee_id=x",
        "per_page=101",
        "cursor=-1",
        "search=",
        "unknown=1",
    ] {
        assert_eq!(
            call(
                &pool,
                "GET",
                &format!("{}/issues?{bad}", w.base),
                Some(&w.guest),
                Value::Null
            )
            .await
            .0,
            400,
            "{bad}"
        );
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn discussions_threads_and_reactions(pool: PgPool) {
    let w = world(&pool).await;
    new_issue(&pool, &w, &w.guest, json!({"title":"Topic"})).await;
    let issue = format!("{}/issues/1", w.base);
    let comment = ok(
        &pool,
        "POST",
        &format!("{issue}/notes"),
        &w.guest,
        json!({"body":"**First**"}),
    )
    .await;
    assert!(
        comment["body_html"]
            .as_str()
            .unwrap()
            .contains("<strong>First</strong>")
    );
    // Replying to an individual comment turns it into a thread.
    ok(
        &pool,
        "POST",
        &format!("{issue}/discussions/{}/notes", comment["discussion_id"]),
        &w.developer,
        json!({"body":"Second"}),
    )
    .await;
    let thread = ok(
        &pool,
        "POST",
        &format!("{issue}/discussions"),
        &w.developer,
        json!({"body":"Thread"}),
    )
    .await;
    assert_eq!(
        (
            thread["individual_note"].clone(),
            thread["resolvable"].clone()
        ),
        (json!(false), json!(true))
    );
    let list = ok(
        &pool,
        "GET",
        &format!("{issue}/discussions"),
        &w.guest,
        Value::Null,
    )
    .await;
    assert_eq!(list[0]["individual_note"], false);
    assert_eq!(list[0]["notes"].as_array().unwrap().len(), 2);
    let issue_json = ok(&pool, "GET", &issue, &w.guest, Value::Null).await;
    assert_eq!(issue_json["user_notes_count"], 3);
    // System notes cannot be replied to; unknown discussions are 404.
    ok(
        &pool,
        "PATCH",
        &issue,
        &w.reporter,
        json!({"title":"Topic!"}),
    )
    .await;
    let list = ok(
        &pool,
        "GET",
        &format!("{issue}/discussions"),
        &w.guest,
        Value::Null,
    )
    .await;
    let system = list
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["notes"][0]["system"] == true)
        .unwrap();
    for discussion in [system["id"].as_i64().unwrap(), 999_999] {
        assert_eq!(
            call(
                &pool,
                "POST",
                &format!("{issue}/discussions/{discussion}/notes"),
                Some(&w.guest),
                json!({"body":"x"})
            )
            .await
            .0,
            404
        );
    }
    let system_note = system["notes"][0]["id"].as_i64().unwrap();
    for (method, body) in [("PATCH", json!({"body":"x"})), ("DELETE", Value::Null)] {
        assert_eq!(
            call(
                &pool,
                method,
                &format!("{issue}/notes/{system_note}"),
                Some(&w.owner),
                body
            )
            .await
            .0,
            404
        );
    }
    // Resolving: only resolvable threads.
    let resolved = ok(
        &pool,
        "PUT",
        &format!("{issue}/discussions/{}/resolve", thread["id"]),
        &w.guest,
        json!({"resolved":true}),
    )
    .await;
    assert_eq!(
        (
            resolved["resolved"].clone(),
            resolved["resolved_by"]["id"].clone()
        ),
        (json!(true), json!(w.guest.user_id))
    );
    assert_eq!(
        call(
            &pool,
            "PUT",
            &format!("{issue}/discussions/{}/resolve", system["id"]),
            Some(&w.guest),
            json!({"resolved":true})
        )
        .await
        .0,
        400
    );
    // Reactions are unique per user and emoji.
    let reactions = format!("{issue}/reactions");
    ok(
        &pool,
        "POST",
        &reactions,
        &w.guest,
        json!({"name":"thumbsup"}),
    )
    .await;
    assert_eq!(
        call(
            &pool,
            "POST",
            &reactions,
            Some(&w.guest),
            json!({"name":"thumbsup"})
        )
        .await
        .0,
        409
    );
    ok(
        &pool,
        "POST",
        &reactions,
        &w.developer,
        json!({"name":"thumbsup"}),
    )
    .await;
    ok(
        &pool,
        "POST",
        &reactions,
        &w.developer,
        json!({"name":"thumbsdown"}),
    )
    .await;
    let issue_json = ok(&pool, "GET", &issue, &w.guest, Value::Null).await;
    assert_eq!(
        (
            issue_json["upvotes"].clone(),
            issue_json["downvotes"].clone()
        ),
        (json!(2), json!(1))
    );
    assert_eq!(
        ok(&pool, "GET", &reactions, &w.guest, Value::Null)
            .await
            .as_array()
            .unwrap()
            .len(),
        3
    );
    for bad in ["Thumbs Up", "", "<script>"] {
        assert_eq!(
            call(
                &pool,
                "POST",
                &reactions,
                Some(&w.guest),
                json!({"name":bad})
            )
            .await
            .0,
            400
        );
    }
    assert_eq!(
        call(
            &pool,
            "DELETE",
            &format!("{reactions}?name=tada"),
            Some(&w.guest),
            Value::Null
        )
        .await
        .0,
        404
    );
    assert_eq!(
        call(
            &pool,
            "POST",
            &format!("{issue}/notes/{system_note}/reactions"),
            Some(&w.guest),
            json!({"name":"tada"})
        )
        .await
        .0,
        404
    );
    // Deleting the last note of a discussion removes the discussion and its reactions.
    let lone = ok(
        &pool,
        "POST",
        &format!("{issue}/notes"),
        &w.guest,
        json!({"body":"bye"}),
    )
    .await;
    ok(
        &pool,
        "POST",
        &format!("{issue}/notes/{}/reactions", lone["id"]),
        &w.owner,
        json!({"name":"wave"}),
    )
    .await;
    assert_eq!(
        call(
            &pool,
            "DELETE",
            &format!("{issue}/notes/{}", lone["id"]),
            Some(&w.guest),
            Value::Null
        )
        .await
        .0,
        204
    );
    let count: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "c!" FROM discussions WHERE id=$1"#,
        lone["discussion_id"].as_i64().unwrap()
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 0);
    let reactions_left: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "c!" FROM reactions WHERE target_type='note' AND target_id=$1"#,
        lone["id"].as_i64().unwrap()
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(reactions_left, 0);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn validation_and_archived_projects(pool: PgPool) {
    let w = world(&pool).await;
    let issues = format!("{}/issues", w.base);
    let long = "x".repeat(256);
    let huge = "x".repeat(100 * 1024 + 1);
    for body in [
        json!({"title":""}),
        json!({"title":"  "}),
        json!({"title":long}),
        json!({"title":"ok","description":huge}),
        json!({"title":"ok","due_date":"2026-02-30"}),
        json!({"title":"ok","labels":["missing"]}),
        json!({"title":"ok","milestone_id":12345}),
        json!({"title":"ok","assignee_ids":[w.outsider.user_id]}),
    ] {
        assert_eq!(
            call(&pool, "POST", &issues, Some(&w.owner), body.clone())
                .await
                .0,
            400,
            "{body}"
        );
    }
    // Unknown fields are refused by the JSON extractor, as everywhere in the API.
    assert_eq!(
        call(
            &pool,
            "POST",
            &issues,
            Some(&w.owner),
            json!({"title":"ok","unknown":true})
        )
        .await
        .0,
        422
    );
    new_issue(&pool, &w, &w.owner, json!({"title":"Valid"})).await;
    for body in [
        json!({"state_event":"shut"}),
        json!({"milestone_id":-1}),
        json!({"assignee_ids":[0]}),
    ] {
        assert_eq!(
            call(&pool, "PATCH", &format!("{issues}/1"), Some(&w.owner), body)
                .await
                .0,
            400
        );
    }
    assert_eq!(
        call(
            &pool,
            "POST",
            &format!("{issues}/1/notes"),
            Some(&w.owner),
            json!({"body":"   "})
        )
        .await
        .0,
        400
    );
    let labels = format!("{}/labels", w.base);
    for body in [
        json!({"name":"a,b","color":"#fff"}),
        json!({"name":"ok","color":"red"}),
        json!({"name":"","color":"#fff"}),
    ] {
        assert_eq!(
            call(&pool, "POST", &labels, Some(&w.owner), body).await.0,
            400
        );
    }
    let milestones = format!("{}/milestones", w.base);
    assert_eq!(
        call(
            &pool,
            "POST",
            &milestones,
            Some(&w.owner),
            json!({"title":"m","start_date":"2026-02-01","due_date":"2026-01-01"})
        )
        .await
        .0,
        400
    );
    let m = ok(
        &pool,
        "POST",
        &milestones,
        &w.owner,
        json!({"title":"m","start_date":"2026-02-01"}),
    )
    .await;
    assert_eq!(
        call(
            &pool,
            "PATCH",
            &format!("{milestones}/{}", m["id"]),
            Some(&w.owner),
            json!({"due_date":"2026-01-01"})
        )
        .await
        .0,
        400
    );
    assert_eq!(
        call(
            &pool,
            "POST",
            &milestones,
            Some(&w.owner),
            json!({"title":"m"})
        )
        .await
        .0,
        409
    );
    assert_eq!(
        call(
            &pool,
            "PUT",
            &format!("{issues}/bulk"),
            Some(&w.owner),
            json!({"iids":[1]})
        )
        .await
        .0,
        400
    );
    let bulk = ok(
        &pool,
        "PUT",
        &format!("{issues}/bulk"),
        &w.owner,
        json!({"iids":[1,1,99],"state_event":"close"}),
    )
    .await;
    assert_eq!(bulk, json!({"iids":[1]}));
    // Archived projects are read-only.
    sqlx::query!(
        "UPDATE projects SET archived_at=now() WHERE id=$1",
        w.project_id
    )
    .execute(&pool)
    .await
    .unwrap();
    ok(&pool, "GET", &format!("{issues}/1"), &w.guest, Value::Null).await;
    for (method, path, body) in [
        ("POST", issues.clone(), json!({"title":"x"})),
        ("PATCH", format!("{issues}/1"), json!({"title":"x"})),
        ("POST", format!("{issues}/1/notes"), json!({"body":"x"})),
        (
            "POST",
            format!("{issues}/1/reactions"),
            json!({"name":"tada"}),
        ),
        ("POST", labels.clone(), json!({"name":"x","color":"#fff"})),
    ] {
        assert_eq!(
            call(&pool, method, &path, Some(&w.owner), body).await.0,
            409,
            "{method} {path}"
        );
    }
    // A disabled issue tracker hides issues entirely.
    sqlx::query!(
        "UPDATE projects SET issues_enabled=false WHERE id=$1",
        w.project_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        call(
            &pool,
            "GET",
            &format!("{issues}/1"),
            Some(&w.owner),
            Value::Null
        )
        .await
        .0,
        404
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn internal_projects_admit_signed_in_users(pool: PgPool) {
    let w = world(&pool).await;
    sqlx::query!(
        "UPDATE projects SET visibility='internal' WHERE id=$1",
        w.project_id
    )
    .execute(&pool)
    .await
    .unwrap();
    new_issue(
        &pool,
        &w,
        &w.reporter,
        json!({"title":"Secret","confidential":true}),
    )
    .await;
    let mine = new_issue(&pool, &w, &w.outsider, json!({"title":"From a non-member"})).await;
    assert_eq!(mine["author"]["id"], w.outsider.user_id);
    let list = ok(
        &pool,
        "GET",
        &format!("{}/issues", w.base),
        &w.outsider,
        Value::Null,
    )
    .await;
    assert_eq!(titles(&list), ["From a non-member"]);
    // Non-members cannot be assigned; members can.
    assert_eq!(
        call(
            &pool,
            "PATCH",
            &format!("{}/issues/2", w.base),
            Some(&w.reporter),
            json!({"assignee_ids":[w.outsider.user_id]})
        )
        .await
        .0,
        400
    );
    assert_eq!(
        call(
            &pool,
            "POST",
            &format!("{}/labels", w.base),
            Some(&w.outsider),
            json!({"name":"x","color":"#fff"})
        )
        .await
        .0,
        403
    );
}

/// Assigning and mentioning yourself fills your own list, as in GitLab.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn acting_on_yourself_creates_todos(pool: PgPool) {
    let w = world(&pool).await;
    let me = &w.reporter;
    let name = sqlx::query_scalar!(
        r#"SELECT username::text AS "u!" FROM users WHERE id=$1"#,
        me.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    new_issue(
        &pool,
        &w,
        me,
        json!({"title":"Mine","assignee_ids":[me.user_id]}),
    )
    .await;
    let todos = ok(&pool, "GET", "/todos", me, Value::Null).await;
    assert_eq!(todos.as_array().unwrap().len(), 1);
    assert_eq!(todos[0]["action_name"], "assigned");
    assert_eq!(todos[0]["author"]["id"], me.user_id);
    // Commenting resolves it; the comment's own mention is a new one.
    ok(
        &pool,
        "POST",
        &format!("{}/issues/1/notes", w.base),
        me,
        json!({"body":format!("remember this @{name}")}),
    )
    .await;
    let todos = ok(&pool, "GET", "/todos", me, Value::Null).await;
    assert_eq!(todos.as_array().unwrap().len(), 1);
    assert_eq!(todos[0]["action_name"], "mentioned");
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn todos_are_added_by_hand_and_restored(pool: PgPool) {
    let w = world(&pool).await;
    new_issue(&pool, &w, &w.reporter, json!({"title":"Open"})).await;
    new_issue(
        &pool,
        &w,
        &w.reporter,
        json!({"title":"Secret","confidential":true}),
    )
    .await;
    let open = format!("{}/issues/1/todo", w.base);
    let secret = format!("{}/issues/2/todo", w.base);
    for method in ["GET", "POST", "DELETE"] {
        for (path, session) in [
            (&open, None),
            (&open, Some(&w.outsider)),
            (&secret, Some(&w.guest)),
        ] {
            assert_eq!(
                call(&pool, method, path, session, Value::Null).await.0,
                404,
                "{method} {path}"
            );
        }
    }
    let guest = &w.guest;
    let pending = |v: bool| json!({"pending": v});
    assert_eq!(
        ok(&pool, "GET", &open, guest, Value::Null).await,
        pending(false)
    );
    // Adding twice keeps one to-do.
    for _ in 0..2 {
        assert_eq!(
            ok(&pool, "POST", &open, guest, Value::Null).await,
            pending(true)
        );
    }
    assert_eq!(
        ok(&pool, "GET", &open, guest, Value::Null).await,
        pending(true)
    );
    let todos = ok(&pool, "GET", "/todos", guest, Value::Null).await;
    assert_eq!(todos.as_array().unwrap().len(), 1);
    assert_eq!(todos[0]["action_name"], "marked");
    assert_eq!(
        ok(&pool, "DELETE", &open, guest, Value::Null).await,
        pending(false)
    );
    assert_eq!(
        ok(&pool, "GET", "/todos", guest, Value::Null).await,
        json!([])
    );
    // Only its owner can restore a done to-do.
    let restore = format!("/todos/{}/restore", todos[0]["id"]);
    for session in [None, Some(&w.owner)] {
        assert_eq!(
            call(&pool, "POST", &restore, session, Value::Null).await.0,
            404
        );
    }
    assert_eq!(
        call(&pool, "POST", &restore, Some(guest), Value::Null)
            .await
            .0,
        204
    );
    assert_eq!(
        ok(&pool, "GET", "/todos/count", guest, Value::Null).await["pending"],
        1
    );
}

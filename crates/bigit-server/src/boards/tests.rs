//! Boards: authorization matrix for every endpoint, list semantics, moves (labels, state,
//! system notes), ordering with rebalancing, concurrency, pagination and the group board
//! leak matrix.
use crate::identity::tests::{TestSession, signed_in};
use crate::issues::tests::{World, call, new_issue, ok, world};
use bigit_db::{PgPool, namespaces as ns};
use serde_json::{Value, json};

async fn label(pool: &PgPool, w: &World, owner: &str, name: &str) -> i64 {
    ok(
        pool,
        "POST",
        &format!("{owner}/labels"),
        &w.owner,
        json!({"name":name,"color":"#ABC"}),
    )
    .await["id"]
        .as_i64()
        .unwrap()
}

/// Anonymous and outsiders get 404, `below` gets `status`, `allowed` succeeds.
async fn matrix(
    pool: &PgPool,
    w: &World,
    method: &str,
    path: &str,
    input: Value,
    below: Option<(&TestSession, u16)>,
    allowed: &TestSession,
) -> Value {
    for s in [None, Some(&w.outsider)] {
        let (status, _) = call(pool, method, path, s, input.clone()).await;
        assert_eq!(status, 404, "{method} {path} without access");
    }
    if let Some((session, status)) = below {
        let (got, body) = call(pool, method, path, Some(session), input.clone()).await;
        assert_eq!(got.as_u16(), status, "{method} {path} below: {body}");
    }
    ok(pool, method, path, allowed, input).await
}

fn ids(v: &Value) -> Vec<i64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|i| i["iid"].as_i64().unwrap())
        .collect()
}

fn list_of(board: &Value, kind: &str) -> i64 {
    board["lists"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["list_type"] == kind)
        .unwrap()["id"]
        .as_i64()
        .unwrap()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn board_endpoint_matrix(pool: PgPool) {
    let w = world(&pool).await;
    let bug = label(&pool, &w, &w.base, "bug").await;
    let boards = format!("{}/boards", w.base);
    // Reporter+ configures boards; Guests read them.
    let board = matrix(
        &pool,
        &w,
        "POST",
        &boards,
        json!({"name":"Development"}),
        Some((&w.guest, 403)),
        &w.reporter,
    )
    .await;
    assert_eq!(board["lists"].as_array().unwrap().len(), 2);
    let id = board["id"].as_i64().unwrap();
    let path = format!("{boards}/{id}");
    matrix(&pool, &w, "GET", &boards, Value::Null, None, &w.guest).await;
    matrix(&pool, &w, "GET", &path, Value::Null, None, &w.guest).await;
    matrix(
        &pool,
        &w,
        "PUT",
        &path,
        json!({"name":"Dev","hide_closed_list":true}),
        Some((&w.guest, 403)),
        &w.reporter,
    )
    .await;
    let lists = format!("{path}/lists");
    matrix(&pool, &w, "GET", &lists, Value::Null, None, &w.guest).await;
    let list = matrix(
        &pool,
        &w,
        "POST",
        &lists,
        json!({"label_id":bug}),
        Some((&w.guest, 403)),
        &w.reporter,
    )
    .await;
    assert_eq!(list["list_type"], "label");
    assert_eq!(list["label"]["name"], "bug");
    let list_path = format!("{lists}/{}", list["id"]);
    matrix(
        &pool,
        &w,
        "PUT",
        &list_path,
        json!({"position":0}),
        Some((&w.guest, 403)),
        &w.reporter,
    )
    .await;
    matrix(
        &pool,
        &w,
        "GET",
        &format!("{list_path}/issues"),
        Value::Null,
        None,
        &w.guest,
    )
    .await;
    new_issue(&pool, &w, &w.guest, json!({"title":"A"})).await;
    new_issue(&pool, &w, &w.guest, json!({"title":"B"})).await;
    let first = ok(
        &pool,
        "GET",
        &format!("{}/issues/1", w.base),
        &w.guest,
        Value::Null,
    )
    .await;
    matrix(
        &pool,
        &w,
        "PUT",
        &format!("{}/issues/2/reorder", w.base),
        json!({"move_after_id":first["id"]}),
        Some((&w.guest, 403)),
        &w.reporter,
    )
    .await;
    let backlog = list_of(&board, "backlog");
    matrix(
        &pool,
        &w,
        "POST",
        &format!("{}/issues/1/move", w.base),
        json!({"board_id":id,"from_list_id":backlog,"to_list_id":list["id"]}),
        Some((&w.guest, 403)),
        &w.reporter,
    )
    .await;
    for (method, p) in [("DELETE", list_path.as_str()), ("DELETE", path.as_str())] {
        for s in [None, Some(&w.outsider)] {
            assert_eq!(call(&pool, method, p, s, Value::Null).await.0, 404);
        }
        assert_eq!(
            call(&pool, method, p, Some(&w.guest), Value::Null).await.0,
            403
        );
        assert_eq!(
            call(&pool, method, p, Some(&w.reporter), Value::Null)
                .await
                .0,
            204
        );
    }
    assert_eq!(
        call(&pool, "GET", &path, Some(&w.owner), Value::Null)
            .await
            .0,
        404
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn group_board_endpoint_matrix(pool: PgPool) {
    let w = world(&pool).await;
    let group = format!("/groups/{}", w.group_id);
    let bug = label(&pool, &w, &group, "bug").await;
    let boards = format!("{group}/boards");
    let board = matrix(
        &pool,
        &w,
        "POST",
        &boards,
        json!({"name":"Team"}),
        Some((&w.guest, 403)),
        &w.reporter,
    )
    .await;
    let path = format!("{boards}/{}", board["id"]);
    matrix(&pool, &w, "GET", &boards, Value::Null, None, &w.guest).await;
    matrix(&pool, &w, "GET", &path, Value::Null, None, &w.guest).await;
    matrix(
        &pool,
        &w,
        "PUT",
        &path,
        json!({"hide_backlog_list":true}),
        Some((&w.guest, 403)),
        &w.reporter,
    )
    .await;
    let lists = format!("{path}/lists");
    matrix(&pool, &w, "GET", &lists, Value::Null, None, &w.guest).await;
    let list = matrix(
        &pool,
        &w,
        "POST",
        &lists,
        json!({"label_id":bug}),
        Some((&w.guest, 403)),
        &w.reporter,
    )
    .await;
    let list_path = format!("{lists}/{}", list["id"]);
    matrix(
        &pool,
        &w,
        "PUT",
        &list_path,
        json!({"position":3}),
        Some((&w.guest, 403)),
        &w.reporter,
    )
    .await;
    matrix(
        &pool,
        &w,
        "GET",
        &format!("{list_path}/issues"),
        Value::Null,
        None,
        &w.guest,
    )
    .await;
    // Project labels cannot be used on a group board.
    let local = label(&pool, &w, &w.base, "local").await;
    let (status, _) = call(
        &pool,
        "POST",
        &lists,
        Some(&w.owner),
        json!({"label_id":local}),
    )
    .await;
    assert_eq!(status, 400);
    let (status, _) = call(
        &pool,
        "POST",
        &lists,
        Some(&w.owner),
        json!({"label_id":bug}),
    )
    .await;
    assert_eq!(status, 409, "one list per label");
    assert_eq!(
        call(&pool, "DELETE", &list_path, Some(&w.guest), Value::Null)
            .await
            .0,
        403
    );
    assert_eq!(
        call(&pool, "DELETE", &list_path, Some(&w.reporter), Value::Null)
            .await
            .0,
        204
    );
    // Backlog and closed lists are hidden, not deleted.
    let closed = format!("{lists}/{}", list_of(&board, "closed"));
    assert_eq!(
        call(&pool, "DELETE", &closed, Some(&w.reporter), Value::Null)
            .await
            .0,
        400
    );
    // A project board is not reachable through the group routes.
    let project_board = ok(
        &pool,
        "POST",
        &format!("{}/boards", w.base),
        &w.owner,
        json!({"name":"P"}),
    )
    .await;
    let (status, _) = call(
        &pool,
        "GET",
        &format!("{boards}/{}", project_board["id"]),
        Some(&w.owner),
        Value::Null,
    )
    .await;
    assert_eq!(status, 404);
    assert_eq!(
        call(&pool, "DELETE", &path, Some(&w.guest), Value::Null)
            .await
            .0,
        403
    );
    assert_eq!(
        call(&pool, "DELETE", &path, Some(&w.reporter), Value::Null)
            .await
            .0,
        204
    );
}

async fn issue_id(pool: &PgPool, w: &World, iid: i64) -> i64 {
    sqlx::query_scalar!(
        "SELECT id FROM issues WHERE project_id=$1 AND iid=$2",
        w.project_id,
        iid
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn list_issues(pool: &PgPool, s: &TestSession, path: &str) -> Vec<i64> {
    ids(&ok(
        pool,
        "GET",
        &format!("{path}/issues?per_page=100"),
        s,
        Value::Null,
    )
    .await)
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn moves_swap_labels_close_reopen_and_note(pool: PgPool) {
    let w = world(&pool).await;
    let doing = label(&pool, &w, &w.base, "doing").await;
    let review = label(&pool, &w, &w.base, "review").await;
    label(&pool, &w, &w.base, "other").await;
    let board = ok(
        &pool,
        "POST",
        &format!("{}/boards", w.base),
        &w.owner,
        json!({"name":"B"}),
    )
    .await;
    let base = format!("{}/boards/{}/lists", w.base, board["id"]);
    let l_doing = ok(&pool, "POST", &base, &w.owner, json!({"label_id":doing})).await["id"]
        .as_i64()
        .unwrap();
    let l_review = ok(&pool, "POST", &base, &w.owner, json!({"label_id":review})).await["id"]
        .as_i64()
        .unwrap();
    let backlog = list_of(&board, "backlog");
    let closed = list_of(&board, "closed");
    new_issue(
        &pool,
        &w,
        &w.reporter,
        json!({"title":"One","labels":["other"]}),
    )
    .await;
    new_issue(
        &pool,
        &w,
        &w.reporter,
        json!({"title":"Two","labels":["doing"]}),
    )
    .await;
    assert_eq!(
        list_issues(&pool, &w.guest, &format!("{base}/{backlog}")).await,
        [1]
    );
    assert_eq!(
        list_issues(&pool, &w.guest, &format!("{base}/{l_doing}")).await,
        [2]
    );
    // Label list to label list swaps the labels and keeps the others.
    let moved = ok(
        &pool,
        "POST",
        &format!("{}/issues/2/move", w.base),
        &w.reporter,
        json!({"board_id":board["id"],"from_list_id":l_doing,"to_list_id":l_review}),
    )
    .await;
    let labels: Vec<&str> = moved["labels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["name"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["review"]);
    // Backlog to a label list adds the label.
    ok(
        &pool,
        "POST",
        &format!("{}/issues/1/move", w.base),
        &w.reporter,
        json!({"board_id":board["id"],"from_list_id":backlog,"to_list_id":l_review}),
    )
    .await;
    assert!(
        list_issues(&pool, &w.guest, &format!("{base}/{backlog}"))
            .await
            .is_empty()
    );
    // To the closed list closes and removes the list label; out of it reopens.
    let closed_issue = ok(
        &pool,
        "POST",
        &format!("{}/issues/2/move", w.base),
        &w.reporter,
        json!({"board_id":board["id"],"from_list_id":l_review,"to_list_id":closed}),
    )
    .await;
    assert_eq!(closed_issue["state"], "closed");
    assert!(closed_issue["labels"].as_array().unwrap().is_empty());
    assert_eq!(
        list_issues(&pool, &w.guest, &format!("{base}/{closed}")).await,
        [2]
    );
    let reopened = ok(
        &pool,
        "POST",
        &format!("{}/issues/2/move", w.base),
        &w.reporter,
        json!({"board_id":board["id"],"from_list_id":closed,"to_list_id":l_doing}),
    )
    .await;
    assert_eq!(reopened["state"], "opened");
    let lists = ok(&pool, "GET", &base, &w.guest, Value::Null).await;
    let counts: Vec<(String, i64)> = lists
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            (
                l["list_type"].as_str().unwrap().to_owned(),
                l["issues_count"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        counts,
        [
            ("backlog".into(), 0),
            ("label".into(), 1),
            ("label".into(), 1),
            ("closed".into(), 0)
        ]
    );
    // Moves leave system notes, events and closed_by like any update.
    let issue2 = issue_id(&pool, &w, 2).await;
    let notes: Vec<String> = sqlx::query_scalar!(
        "SELECT n.body_md FROM notes n JOIN discussions d ON d.id=n.discussion_id
        WHERE d.noteable_type='issue' AND d.noteable_id=$1 AND n.system ORDER BY n.id",
        issue2
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        notes
            .iter()
            .any(|n| n.contains("~review") || n.contains("review")),
        "{notes:?}"
    );
    assert!(notes.iter().any(|n| n.contains("closed")), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("reopened")), "{notes:?}");
    // Lists of a board that are not the issue's lists are refused.
    let other = ok(
        &pool,
        "POST",
        &format!("{}/boards", w.base),
        &w.owner,
        json!({"name":"C"}),
    )
    .await;
    let (status, _) = call(
        &pool,
        "POST",
        &format!("{}/issues/1/move", w.base),
        Some(&w.reporter),
        json!({"board_id":board["id"],"from_list_id":list_of(&other, "backlog"),"to_list_id":l_doing}),
    )
    .await;
    assert_eq!(status, 400);
    // Unknown boards are 404.
    let (status, _) = call(
        &pool,
        "POST",
        &format!("{}/issues/1/move", w.base),
        Some(&w.reporter),
        json!({"board_id":999_999,"from_list_id":backlog,"to_list_id":l_doing}),
    )
    .await;
    assert_eq!(status, 404);
}

async fn reorder(
    pool: &PgPool,
    w: &World,
    iid: i64,
    before: Option<i64>,
    after: Option<i64>,
) -> u16 {
    let mut input = json!({});
    if let Some(b) = before {
        input["move_before_id"] = json!(issue_id(pool, w, b).await);
    }
    if let Some(a) = after {
        input["move_after_id"] = json!(issue_id(pool, w, a).await);
    }
    call(
        pool,
        "PUT",
        &format!("{}/issues/{iid}/reorder", w.base),
        Some(&w.reporter),
        input,
    )
    .await
    .0
    .as_u16()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn ordering_rebalances_and_rejects_inconsistent_neighbours(pool: PgPool) {
    let w = world(&pool).await;
    let board = ok(
        &pool,
        "POST",
        &format!("{}/boards", w.base),
        &w.owner,
        json!({"name":"B"}),
    )
    .await;
    let backlog = format!(
        "{}/boards/{}/lists/{}",
        w.base,
        board["id"],
        list_of(&board, "backlog")
    );
    for t in 1..=5 {
        new_issue(&pool, &w, &w.guest, json!({"title":format!("I{t}")})).await;
    }
    // Unplaced issues show newest first.
    assert_eq!(
        list_issues(&pool, &w.guest, &backlog).await,
        [5, 4, 3, 2, 1]
    );
    // Moving next to unplaced issues places them first, keeping the displayed order.
    assert_eq!(reorder(&pool, &w, 1, Some(5), Some(4)).await, 200);
    assert_eq!(
        list_issues(&pool, &w.guest, &backlog).await,
        [5, 1, 4, 3, 2]
    );
    // Only a neighbour above: directly below it.
    assert_eq!(reorder(&pool, &w, 2, Some(5), None).await, 200);
    assert_eq!(
        list_issues(&pool, &w.guest, &backlog).await,
        [5, 2, 1, 4, 3]
    );
    // Only a neighbour below: directly above it.
    assert_eq!(reorder(&pool, &w, 3, None, Some(5)).await, 200);
    assert_eq!(
        list_issues(&pool, &w.guest, &backlog).await,
        [3, 5, 2, 1, 4]
    );
    // Neighbours in the wrong order conflict; self and unknown neighbours are invalid.
    assert_eq!(reorder(&pool, &w, 4, Some(1), Some(5)).await, 409);
    assert_eq!(reorder(&pool, &w, 4, Some(4), None).await, 400);
    let (status, _) = call(
        &pool,
        "PUT",
        &format!("{}/issues/4/reorder", w.base),
        Some(&w.reporter),
        json!({"move_before_id":999_999}),
    )
    .await;
    assert_eq!(status, 400);
    // Exhaust the gap between two neighbours: adjacent integers force a rebalance.
    let (i5, i2) = (issue_id(&pool, &w, 5).await, issue_id(&pool, &w, 2).await);
    sqlx::query!("UPDATE issues SET relative_position=100 WHERE id=$1", i5)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query!("UPDATE issues SET relative_position=101 WHERE id=$1", i2)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query!(
        "UPDATE issues SET relative_position=50 WHERE project_id=$1 AND iid=3",
        w.project_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(reorder(&pool, &w, 4, Some(5), Some(2)).await, 200);
    assert_eq!(
        list_issues(&pool, &w.guest, &backlog).await,
        [3, 5, 4, 2, 1]
    );
    let positions: Vec<Option<i64>> = sqlx::query_scalar!(
        "SELECT relative_position FROM issues WHERE project_id=$1 ORDER BY relative_position",
        w.project_id
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let gaps: Vec<i64> = positions
        .windows(2)
        .map(|p| p[1].unwrap() - p[0].unwrap())
        .collect();
    assert!(gaps.iter().all(|g| *g >= 2), "rebalanced: {positions:?}");
    // Keyset pages follow the board order.
    let page = ok(
        &pool,
        "GET",
        &format!("{backlog}/issues?per_page=2"),
        &w.guest,
        Value::Null,
    )
    .await;
    assert_eq!(ids(&page), [3, 5]);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn concurrent_moves_keep_a_total_order(pool: PgPool) {
    let w = std::sync::Arc::new(world(&pool).await);
    let board = ok(
        &pool,
        "POST",
        &format!("{}/boards", w.base),
        &w.owner,
        json!({"name":"B"}),
    )
    .await;
    let backlog = format!(
        "{}/boards/{}/lists/{}",
        w.base,
        board["id"],
        list_of(&board, "backlog")
    );
    for t in 1..=8 {
        new_issue(&pool, &w, &w.guest, json!({"title":format!("I{t}")})).await;
    }
    let anchor = issue_id(&pool, &w, 1).await;
    // Every issue is dropped directly below issue 1 at the same time.
    let mut tasks = Vec::new();
    for iid in 2..=8 {
        let (pool, w) = (pool.clone(), w.clone());
        tasks.push(tokio::spawn(async move {
            call(
                &pool,
                "PUT",
                &format!("{}/issues/{iid}/reorder", w.base),
                Some(&w.reporter),
                json!({"move_before_id":anchor}),
            )
            .await
            .0
        }));
    }
    for t in tasks {
        assert_eq!(t.await.unwrap(), 200);
    }
    let positions: Vec<Option<i64>> = sqlx::query_scalar!(
        "SELECT relative_position FROM issues WHERE project_id=$1",
        w.project_id
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut placed: Vec<i64> = positions.into_iter().map(Option::unwrap).collect();
    placed.sort_unstable();
    placed.dedup();
    assert_eq!(placed.len(), 8, "distinct positions for every issue");
    let order = list_issues(&pool, &w.guest, &backlog).await;
    assert_eq!(order[0], 1);
    assert_eq!(order.len(), 8);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn group_boards_filter_per_project_and_confidentiality(pool: PgPool) {
    let w = world(&pool).await;
    let group = format!("/groups/{}", w.group_id);
    let parent = ns::group(&pool, w.owner.user_id, ns::Lookup::Id(w.group_id))
        .await
        .unwrap()
        .unwrap();
    let sub = ns::create_group(&pool, w.owner.user_id, Some(parent), "Sub".into(), "sub")
        .await
        .unwrap()
        .id;
    let sub_group = || async {
        ns::group(&pool, w.owner.user_id, ns::Lookup::Id(sub))
            .await
            .unwrap()
            .unwrap()
    };
    let other = ns::create_project(
        &pool,
        w.owner.user_id,
        sub_group().await,
        "Other".into(),
        "other",
        "private".into(),
    )
    .await
    .unwrap();
    let off = ns::create_project(
        &pool,
        w.owner.user_id,
        sub_group().await,
        "Off".into(),
        "off",
        "private".into(),
    )
    .await
    .unwrap();
    // A member of the sub project only: not a reader of the parent group's board.
    let project_only = signed_in(&pool, false, false).await;
    ns::add_member(
        &pool,
        w.owner.user_id,
        "project",
        other.id,
        project_only.user_id,
        40,
    )
    .await
    .unwrap()
    .unwrap();
    new_issue(&pool, &w, &w.reporter, json!({"title":"Public"})).await;
    new_issue(
        &pool,
        &w,
        &w.reporter,
        json!({"title":"Secret","confidential":true}),
    )
    .await;
    new_issue(
        &pool,
        &w,
        &w.guest,
        json!({"title":"Mine","confidential":true}),
    )
    .await;
    ok(
        &pool,
        "POST",
        &format!("/projects/{}/issues", other.id),
        &w.owner,
        json!({"title":"Nested"}),
    )
    .await;
    ok(
        &pool,
        "POST",
        &format!("/projects/{}/issues", off.id),
        &w.owner,
        json!({"title":"Disabled"}),
    )
    .await;
    sqlx::query!(
        "UPDATE projects SET issues_enabled=false WHERE id=$1",
        off.id
    )
    .execute(&pool)
    .await
    .unwrap();
    let board = ok(
        &pool,
        "POST",
        &format!("{group}/boards"),
        &w.owner,
        json!({"name":"All"}),
    )
    .await;
    let lists = format!("{group}/boards/{}/lists", board["id"]);
    let backlog = format!("{lists}/{}", list_of(&board, "backlog"));
    let titles = |v: Value| -> Vec<String> {
        let mut t: Vec<String> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["title"].as_str().unwrap().to_owned())
            .collect();
        t.sort();
        t
    };
    let backlog_issues = format!("{backlog}/issues");
    let get = |s| ok(&pool, "GET", &backlog_issues, s, Value::Null);
    assert_eq!(
        titles(get(&w.reporter).await),
        ["Mine", "Nested", "Public", "Secret"]
    );
    // Guests see confidential issues only when they are involved.
    assert_eq!(titles(get(&w.guest).await), ["Mine", "Nested", "Public"]);
    let counts = ok(&pool, "GET", &lists, &w.guest, Value::Null).await;
    assert_eq!(counts[0]["issues_count"], 3);
    let counts = ok(&pool, "GET", &lists, &w.reporter, Value::Null).await;
    assert_eq!(counts[0]["issues_count"], 4);
    for s in [None, Some(&w.outsider)] {
        assert_eq!(
            call(&pool, "GET", &format!("{backlog}/issues"), s, Value::Null)
                .await
                .0,
            404
        );
        assert_eq!(call(&pool, "GET", &lists, s, Value::Null).await.0, 404);
    }
    // A member of the sub project only sees the group board through limited group
    // visibility (GitLab `read_issue_board`), with only their project's issues.
    assert_eq!(titles(get(&project_only).await), ["Nested"]);
    let counts = ok(&pool, "GET", &lists, &project_only, Value::Null).await;
    assert_eq!(counts[0]["issues_count"], 1);
    // Filters apply per project.
    let found = ok(
        &pool,
        "GET",
        &format!("{backlog}/issues?search=nest"),
        &w.guest,
        Value::Null,
    )
    .await;
    assert_eq!(titles(found), ["Nested"]);
    // Moving an issue on the group board from its project: the sub-project Maintainer may
    // (the group is visible to them, the issue is theirs to manage); an outsider may not.
    let (status, _) = call(
        &pool,
        "POST",
        &format!("/projects/{}/issues/1/move", other.id),
        Some(&project_only),
        json!({"board_id":board["id"],"from_list_id":list_of(&board, "backlog"),"to_list_id":list_of(&board, "closed")}),
    )
    .await;
    assert_eq!(status, 200);
    let (status, _) = call(
        &pool,
        "POST",
        &format!("/projects/{}/issues/1/move", other.id),
        Some(&w.outsider),
        json!({"board_id":board["id"],"move_before_id":null,"move_after_id":null}),
    )
    .await;
    assert_eq!(status, 404);
    // Board realtime events stay with group readers (Guest+): limited viewers get none,
    // since a board event can reflect issues of projects hidden from them.
    let id = board["id"].as_i64().unwrap();
    let readable = bigit_db::events::readable(&pool, w.guest.user_id, "board", &[id])
        .await
        .unwrap();
    assert_eq!(readable, [id]);
    let readable = bigit_db::events::readable(&pool, project_only.user_id, "board", &[id])
        .await
        .unwrap();
    assert!(readable.is_empty());
}

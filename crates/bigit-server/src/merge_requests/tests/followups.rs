//! Merge request statistics, project merge settings, merge-base comparison and the group
//! issue and merge request lists.
use super::*;

fn header(response: &axum::response::Response, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .map(|v| v.to_str().unwrap().to_owned())
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn merge_request_statistics_follow_the_list_filters(pool: PgPool) {
    let f = fixture(&pool, 99201).await;
    for branch in ["one", "two", "three"] {
        f.feature(branch);
        f.open(&pool, &f.developer, branch, json!({})).await;
    }
    ok(
        &pool,
        "PATCH",
        &f.mr(2),
        &f.developer,
        json!({"state_event":"close"}),
    )
    .await;
    ok(
        &pool,
        "PUT",
        &format!("{}/merge", f.mr(1)),
        &f.developer,
        json!({}),
    )
    .await;
    let stats = format!("{}/merge_requests_statistics", f.base);
    let all = matrix(
        &pool,
        &f,
        "GET",
        &stats,
        Value::Null,
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    assert_eq!(all, json!({"all":3,"opened":1,"merged":1,"closed":1}));
    // The list's filters apply; a username that matches nobody counts nothing.
    let mine = ok(
        &pool,
        "GET",
        &format!("{stats}?search=three"),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(mine, json!({"all":1,"opened":1,"merged":0,"closed":0}));
    let nobody = ok(
        &pool,
        "GET",
        &format!("{stats}?author_username=nobody-here"),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(nobody["all"], 0);
    // State, ordering and paging belong to the list only; unknown fields are refused.
    for bad in ["state=opened", "per_page=5", "cursor=1", "colour=red"] {
        assert_eq!(
            status(
                &pool,
                "GET",
                &format!("{stats}?{bad}"),
                Some(&f.reporter),
                Value::Null
            )
            .await,
            400,
            "{bad}"
        );
    }
    // Username filters (GitLab's assignee_username / reviewer_username) on the list.
    let developer = ok(&pool, "GET", "/user", &f.developer, Value::Null).await;
    let name = developer["username"].as_str().unwrap().to_owned();
    ok(
        &pool,
        "PATCH",
        &f.mr(3),
        &f.developer,
        json!({"assignee_ids":[f.developer.user_id]}),
    )
    .await;
    let assigned = ok(
        &pool,
        "GET",
        &format!("{}/merge_requests?assignee_username={name}", f.base),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(assigned.as_array().unwrap().len(), 1);
    assert_eq!(assigned[0]["iid"], 3);
    let counted = ok(
        &pool,
        "GET",
        &format!("{stats}?assignee_username={name}"),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(counted["opened"], 1);
    assert_eq!(
        status(
            &pool,
            "GET",
            &format!("{stats}?assignee_id=Any&assignee_username={name}"),
            Some(&f.reporter),
            Value::Null
        )
        .await,
        400
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn merge_settings_need_maintainer_and_are_audited(pool: PgPool) {
    let f = fixture(&pool, 99202).await;
    let path = format!("/projects/{}", f.id);
    let before = ok(&pool, "GET", &path, &f.reporter, Value::Null).await;
    assert_eq!(before["merge_method"], "merge");
    assert_eq!(before["squash_option"], "default_off");
    assert_eq!(
        before["only_allow_merge_if_all_discussions_are_resolved"],
        true
    );
    assert_eq!(before["reset_approvals_on_push"], true);
    assert_eq!(before["remove_source_branch_after_merge"], false);
    let change = json!({"merge_method":"ff","squash_option":"always",
        "only_allow_merge_if_all_discussions_are_resolved":false,
        "reset_approvals_on_push":false,"remove_source_branch_after_merge":true});
    let saved = matrix(
        &pool,
        &f,
        "PATCH",
        &path,
        change.clone(),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;
    for (key, value) in change.as_object().unwrap() {
        assert_eq!(&saved[key], value, "{key}");
    }
    assert_eq!(saved["access_level"], 40);
    // Guests can see the project but not change it.
    assert_eq!(
        status(
            &pool,
            "PATCH",
            &path,
            Some(&f.guest),
            json!({"merge_method":"merge"})
        )
        .await,
        403
    );
    // The merge widget follows the new settings.
    f.feature("feature");
    f.open(&pool, &f.developer, "feature", json!({})).await;
    let check = ok(
        &pool,
        "GET",
        &format!("{}/mergeability", f.mr(1)),
        &f.developer,
        Value::Null,
    )
    .await;
    assert_eq!(check["merge_method"], "ff");
    assert_eq!(check["squash_option"], "always");
    let mr = ok(&pool, "GET", &f.mr(1), &f.developer, Value::Null).await;
    assert_eq!(mr["should_remove_source_branch"], true);
    // Enumerations are validated; an empty update is refused.
    for bad in [
        json!({"merge_method":"rebase_merge"}),
        json!({"squash_option":"sometimes"}),
        json!({}),
        json!({"merge_method":null}),
    ] {
        assert_eq!(
            status(&pool, "PATCH", &path, Some(&f.maintainer), bad.clone()).await,
            400,
            "{bad}"
        );
    }
    // Name, path and visibility stay Owner-only, also together with merge settings.
    assert_eq!(
        status(
            &pool,
            "PATCH",
            &path,
            Some(&f.maintainer),
            json!({"name":"Renamed","merge_method":"merge"})
        )
        .await,
        403
    );
    let both = ok(
        &pool,
        "PATCH",
        &path,
        &f.owner,
        json!({"name":"Renamed","merge_method":"squash"}),
    )
    .await;
    assert_eq!(both["name"], "Renamed");
    assert_eq!(both["merge_method"], "squash");
    let audit = sqlx::query!(
        "SELECT action,details FROM audit_events WHERE entity_type='project' AND entity_id=$1
        AND action IN ('project.merge_settings','project.update') ORDER BY id",
        f.id
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[0].action, "project.merge_settings");
    let details = audit[0].details.clone();
    assert_eq!(
        details["merge_settings"]["merge_method"],
        json!({"old":"merge","new":"ff"})
    );
    assert_eq!(audit[1].action, "project.update");
    assert_eq!(
        audit[1].details.clone()["merge_settings"]["merge_method"],
        json!({"old":"ff","new":"squash"})
    );
    // Archived projects are read-only.
    ok(
        &pool,
        "POST",
        &format!("{path}/archive"),
        &f.owner,
        Value::Null,
    )
    .await;
    assert_eq!(
        status(
            &pool,
            "PATCH",
            &path,
            Some(&f.maintainer),
            json!({"merge_method":"merge"})
        )
        .await,
        409
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn compare_uses_the_merge_base_unless_straight(pool: PgPool) {
    let f = fixture(&pool, 99203).await;
    let feature = f.feature("feature");
    // The target moves on after the branch was cut: a file the branch never touched.
    let main = commit(
        &f.root,
        &[&f.initial],
        &[("app.txt", APP), ("README.md", "# App\n\nMoved on.\n")],
        "Target moves",
    );
    set_branch(&f.root, "main", &main);
    let compare = format!("{}/repository/compare?from=main&to=feature", f.base);
    let result = matrix(
        &pool,
        &f,
        "GET",
        &compare,
        Value::Null,
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    assert_eq!(result["merge_base_sha"], f.initial);
    let files: Vec<&str> = result["diffs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["new_path"].as_str().unwrap())
        .collect();
    assert_eq!(files, ["app.txt"], "only the branch's own change");
    assert_eq!(result["commits"].as_array().unwrap().len(), 1);
    assert_eq!(result["commits"][0]["id"], feature);
    let straight = ok(
        &pool,
        "GET",
        &format!("{compare}&straight=true"),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(straight["merge_base_sha"], Value::Null);
    let mut files: Vec<&str> = straight["diffs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["new_path"].as_str().unwrap())
        .collect();
    files.sort_unstable();
    assert_eq!(files, ["README.md", "app.txt"], "tip against tip");
    // Unrelated histories have no merge base: the diff starts at `from`.
    let orphan = commit(&f.root, &[], &[("other.txt", "x\n")], "Orphan");
    set_branch(&f.root, "orphan", &orphan);
    let unrelated = ok(
        &pool,
        "GET",
        &format!("{}/repository/compare?from=main&to=orphan", f.base),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(unrelated["merge_base_sha"], Value::Null);
    assert_eq!(
        status(
            &pool,
            "GET",
            &format!("{compare}&straight=maybe"),
            Some(&f.reporter),
            Value::Null
        )
        .await,
        400
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn group_lists_cover_subgroups_and_respect_visibility(pool: PgPool) {
    let f = fixture(&pool, 99204).await;
    let group = ns::group(&pool, f.owner.user_id, ns::Lookup::Path("team"))
        .await
        .unwrap()
        .unwrap();
    let sub = ns::create_group(&pool, f.owner.user_id, Some(group), "Sub".into(), "sub")
        .await
        .unwrap();
    let nested = ns::create_project(
        &pool,
        f.owner.user_id,
        sub,
        "Nested".into(),
        "nested",
        "private".into(),
    )
    .await
    .unwrap();
    // A project the group's members cannot read: a sibling group's private project.
    let other = ns::create_group(&pool, f.outsider.user_id, None, "Other".into(), "other")
        .await
        .unwrap();
    let hidden = ns::create_project(
        &pool,
        f.outsider.user_id,
        other,
        "Hidden".into(),
        "hidden",
        "private".into(),
    )
    .await
    .unwrap();
    let base = f.base.clone();
    let nested_base = format!("/projects/{}", nested.id);
    new_issue(&pool, &base, &f.owner, json!({"title":"Top level"})).await;
    new_issue(
        &pool,
        &base,
        &f.owner,
        json!({"title":"Secret","confidential":true}),
    )
    .await;
    new_issue(&pool, &nested_base, &f.owner, json!({"title":"Nested one"})).await;
    new_issue(
        &pool,
        &format!("/projects/{}", hidden.id),
        &f.outsider,
        json!({"title":"Elsewhere"}),
    )
    .await;
    let list = "/groups/team/issues";
    let titles = |v: &Value| -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|i| i["title"].as_str().unwrap().to_owned())
            .collect()
    };
    // Groups are private: anonymous and non-members get 404.
    for s in [None, Some(&f.outsider)] {
        assert_eq!(status(&pool, "GET", list, s, Value::Null).await, 404);
    }
    // Guests see every non-confidential issue of the subtree, newest first.
    let guest = ok(&pool, "GET", list, &f.guest, Value::Null).await;
    assert_eq!(titles(&guest), ["Nested one", "Top level"]);
    assert_eq!(guest[0]["references"]["full"], "team/sub/nested#1");
    // Reporters also see confidential issues.
    let reporter = ok(&pool, "GET", list, &f.reporter, Value::Null).await;
    assert_eq!(titles(&reporter), ["Nested one", "Secret", "Top level"]);
    // Filters and keyset pages across projects.
    let open = ok(
        &pool,
        "GET",
        &format!("{list}?search=nested&state=opened"),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(titles(&open), ["Nested one"]);
    let mut seen = Vec::new();
    let mut next = format!("{list}?per_page=1&sort=asc");
    loop {
        let response = request(&pool, "GET", &next, Some(&f.reporter), None, Value::Null).await;
        assert_eq!(response.status(), 200);
        let cursor = header(&response, "x-next-cursor");
        let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let page: Value = serde_json::from_slice(&bytes).unwrap();
        seen.extend(titles(&page));
        let Some(cursor) = cursor else { break };
        next = format!("{list}?per_page=1&sort=asc&cursor={cursor}");
    }
    assert_eq!(seen, ["Top level", "Secret", "Nested one"]);
    let mut updated = Vec::new();
    let mut next = format!("{list}?per_page=2&order_by=updated_at");
    loop {
        let response = request(&pool, "GET", &next, Some(&f.reporter), None, Value::Null).await;
        let cursor = header(&response, "x-next-cursor");
        let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        updated.extend(titles(&serde_json::from_slice(&bytes).unwrap()));
        let Some(cursor) = cursor else { break };
        next = format!("{list}?per_page=2&order_by=updated_at&cursor={cursor}");
    }
    assert_eq!(updated.len(), 3);
    assert_eq!(
        status(
            &pool,
            "GET",
            &format!("{list}?unknown=1"),
            Some(&f.reporter),
            Value::Null
        )
        .await,
        400
    );
    // The subgroup lists only its own subtree.
    let nested_only = ok(
        &pool,
        "GET",
        "/groups/team%2Fsub/issues",
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(titles(&nested_only), ["Nested one"]);

    // Merge requests need Reporter in their project: guests get an empty list.
    f.feature("feature");
    f.open(&pool, &f.developer, "feature", json!({})).await;
    let mrs = "/groups/team/merge_requests";
    for s in [None, Some(&f.outsider)] {
        assert_eq!(status(&pool, "GET", mrs, s, Value::Null).await, 404);
    }
    let none = ok(&pool, "GET", mrs, &f.guest, Value::Null).await;
    assert_eq!(none, json!([]));
    let visible = ok(&pool, "GET", mrs, &f.reporter, Value::Null).await;
    assert_eq!(visible.as_array().unwrap().len(), 1);
    assert_eq!(visible[0]["references"]["full"], "team/app!1");
    let merged = ok(
        &pool,
        "GET",
        &format!("{mrs}?state=merged"),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(merged, json!([]));

    // Group statistics count what the same viewer's group list shows.
    let stats = "/groups/team/issues_statistics";
    let mr_stats = "/groups/team/merge_requests_statistics";
    for path in [stats, mr_stats] {
        for s in [None, Some(&f.outsider)] {
            assert_eq!(
                status(&pool, "GET", path, s, Value::Null).await,
                404,
                "{path}"
            );
        }
        assert_eq!(
            status(
                &pool,
                "GET",
                &format!("{path}?state=opened"),
                Some(&f.reporter),
                Value::Null
            )
            .await,
            400,
            "{path}"
        );
    }
    let guest = ok(&pool, "GET", stats, &f.guest, Value::Null).await;
    assert_eq!(guest, json!({"all": 2, "opened": 2, "closed": 0}));
    let reporter = ok(&pool, "GET", stats, &f.reporter, Value::Null).await;
    assert_eq!(reporter, json!({"all": 3, "opened": 3, "closed": 0}));
    let filtered = ok(
        &pool,
        "GET",
        &format!("{stats}?search=nested"),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(filtered["all"], 1);
    let nested_stats = ok(
        &pool,
        "GET",
        "/groups/team%2Fsub/issues_statistics",
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(nested_stats["all"], 1);
    let guest_mrs = ok(&pool, "GET", mr_stats, &f.guest, Value::Null).await;
    assert_eq!(
        guest_mrs,
        json!({"all": 0, "opened": 0, "merged": 0, "closed": 0})
    );
    let reporter_mrs = ok(&pool, "GET", mr_stats, &f.reporter, Value::Null).await;
    assert_eq!(
        reporter_mrs,
        json!({"all": 1, "opened": 1, "merged": 0, "closed": 0})
    );
}

//! The MCP endpoint end to end: token and address checks, permissions, and the owner's
//! own access as the upper limit.
use super::*;
use crate::{
    authorization_tests::request,
    identity::tests::{TestSession, master_key, signed_in},
    refs::storage,
};
use bigit_db::namespaces as ns;
use bigit_git::repo;
use std::net::SocketAddr;

const HOME: &str = "203.0.113.7";

async fn read(r: Response) -> (u16, Value) {
    let status = r.status().as_u16();
    let bytes = to_bytes(r.into_body(), 4 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

async fn rest(
    pool: &PgPool,
    method: &str,
    path: &str,
    s: &TestSession,
    input: Value,
) -> (u16, Value) {
    read(request(pool, method, path, Some(s), None, input).await).await
}

/// Posts `message` from `ip` with extra headers.
async fn post(
    pool: &PgPool,
    token: &str,
    ip: &str,
    headers: &[(&str, &str)],
    message: &Value,
) -> (u16, Value) {
    let mut r = Request::post("/api/v1/mcp")
        .header("content-type", "application/json")
        .extension(axum::extract::ConnectInfo(SocketAddr::new(
            ip.parse().unwrap(),
            9,
        )))
        .extension(pool.clone());
    if !token.is_empty() {
        r = r.header("authorization", format!("Bearer {token}"));
    }
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    let r = r.body(Body::from(message.to_string())).unwrap();
    read(crate::routes::app().oneshot(r).await.unwrap()).await
}

fn rpc(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
}

/// Calls a tool from the allowed address: its text and whether it failed.
async fn tool(pool: &PgPool, token: &str, name: &str, arguments: Value) -> (String, bool) {
    let message = rpc("tools/call", json!({"name":name,"arguments":arguments}));
    let (status, v) = post(pool, token, HOME, &[], &message).await;
    assert_eq!(status, 200, "{v}");
    (
        v["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned(),
        v["result"]["isError"].as_bool().unwrap(),
    )
}

fn soon() -> String {
    (OffsetDateTime::now_utc() + time::Duration::days(30))
        .format(&Rfc3339)
        .unwrap()
}

async fn token(pool: &PgPool, s: &TestSession, permissions: &[&str]) -> (i64, String) {
    let input =
        json!({"name":"Claude","permissions":permissions,"allowed_ips":[HOME],"expires_at":soon()});
    let (status, v) = rest(pool, "POST", "/user/mcp/tokens", s, input).await;
    assert_eq!(status, 200, "{v}");
    (
        v["id"].as_i64().unwrap(),
        v["token"].as_str().unwrap().to_owned(),
    )
}

#[test]
fn addresses_are_normalised_and_bounded() {
    for (raw, expected) in [
        ("203.0.113.7", Some("203.0.113.7/32")),
        (" 10.1.2.3/8 ", Some("10.0.0.0/8")),
        ("::ffff:10.1.2.3", Some("10.1.2.3/32")),
        ("2001:db8::5/64", Some("2001:db8::/64")),
        ("2001:db8::5", Some("2001:db8::5/128")),
        ("0.0.0.0/0", None),
        ("128.0.0.0/1", None),
        ("0.0.0.0", None),
        ("::/0", None),
        ("2000::/3", None),
        ("10.0.0.0/33", None),
        ("example.com", None),
        ("", None),
    ] {
        assert_eq!(block(raw).as_deref(), expected, "{raw}");
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn tokens_are_managed_by_their_owner_in_sudo_mode(pool: PgPool) {
    let owner = signed_in(&pool, false, true).await;
    let plain = signed_in(&pool, false, false).await;
    let other = signed_in(&pool, false, true).await;
    let good = json!({"name":"Claude","permissions":["issues:read"],"allowed_ips":[HOME],"expires_at":soon()});
    let (id, raw) = token(&pool, &owner, &["issues:read"]).await;
    let one = format!("/user/mcp/tokens/{id}");
    let change = json!({"name":"Codex","permissions":["wiki:read","projects:read"],"allowed_ips":["10.0.0.9/24"]});
    for (method, path, input) in [
        ("GET", "/user/mcp", Value::Null),
        ("POST", "/user/mcp/tokens", good.clone()),
        ("PUT", one.as_str(), change.clone()),
        ("DELETE", one.as_str(), Value::Null),
    ] {
        let anonymous = request(&pool, method, path, None, None, input.clone()).await;
        assert!(
            matches!(anonymous.status().as_u16(), 401 | 403),
            "anonymous {method}"
        );
        let (status, _) = rest(&pool, method, path, &plain, input.clone()).await;
        assert_eq!(
            status,
            if method == "GET" { 200 } else { 403 },
            "no sudo {method}"
        );
        if path == one {
            let (status, _) = rest(&pool, method, path, &other, input).await;
            assert_eq!(status, 404, "foreign {method}");
        }
    }
    // The allowlist and at least one permission are mandatory.
    for (field, value) in [
        ("allowed_ips", json!([])),
        ("allowed_ips", json!(["0.0.0.0/0"])),
        ("permissions", json!([])),
        ("permissions", json!(["admin"])),
        ("name", json!(" ")),
        ("expires_at", json!("2020-01-01T00:00:00Z")),
        ("expires_at", json!("2100-01-01T00:00:00Z")),
    ] {
        let mut bad = good.clone();
        bad[field] = value;
        let (status, _) = rest(&pool, "POST", "/user/mcp/tokens", &owner, bad).await;
        assert_eq!(status, 400, "{field}");
    }
    let (_, v) = rest(&pool, "GET", "/user/mcp", &owner, Value::Null).await;
    assert_eq!(v["tokens"][0]["allowed_ips"], json!(["203.0.113.7/32"]));
    assert_eq!(
        v["tokens"][0]["access"],
        json!({"project_ids":null,"group_ids":null})
    );
    assert!(!v.to_string().contains(&raw), "the token is shown once");
    assert_eq!(rest(&pool, "PUT", &one, &owner, change).await.0, 204);
    let (_, v) = rest(&pool, "GET", "/user/mcp", &owner, Value::Null).await;
    assert_eq!(v["tokens"][0]["name"], "Codex");
    assert_eq!(
        v["tokens"][0]["permissions"],
        json!(["projects:read", "wiki:read"])
    );
    assert_eq!(v["tokens"][0]["allowed_ips"], json!(["10.0.0.0/24"]));
    // The new allowlist applies at once.
    let list = rpc("tools/list", json!({}));
    assert_eq!(post(&pool, &raw, HOME, &[], &list).await.0, 403);
    assert_eq!(post(&pool, &raw, "10.0.0.77", &[], &list).await.0, 200);
    assert_eq!(
        rest(&pool, "DELETE", &one, &owner, Value::Null).await.0,
        204
    );
    assert_eq!(post(&pool, &raw, "10.0.0.77", &[], &list).await.0, 401);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn the_endpoint_checks_every_request(pool: PgPool) {
    let owner = signed_in(&pool, false, true).await;
    let (id, raw) = token(&pool, &owner, &["issues:read"]).await;
    let list = rpc("tools/list", json!({}));
    let pat =
        crate::authorization_tests::tokens::token_of(&pool, owner.user_id, &["api"], "live").await;
    for bad in ["", "bgm_short", &format!("bgm_{}", "a".repeat(51)), &pat] {
        assert_eq!(post(&pool, bad, HOME, &[], &list).await.0, 401, "{bad}");
    }
    // A browser session is no credential here, and a foreign page is refused.
    assert_eq!(
        post(&pool, "", HOME, &[("cookie", &owner.cookie)], &list)
            .await
            .0,
        401
    );
    let foreign = [("origin", "https://evil.example")];
    assert_eq!(post(&pool, &raw, HOME, &foreign, &list).await.0, 403);
    // The address comes from the connection, not from a header of an untrusted peer.
    let forged = [("x-bigit-client-ip", HOME), ("x-forwarded-for", HOME)];
    let (status, v) = post(&pool, &raw, "198.51.100.1", &forged, &list).await;
    assert_eq!(status, 403);
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("198.51.100.1")
    );
    // An MCP token is worth nothing on the REST API.
    for (method, path) in [
        ("GET", "/user"),
        ("GET", "/projects"),
        ("POST", "/user/tokens"),
    ] {
        let r = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"))
            .header("authorization", format!("Bearer {raw}"))
            .extension(pool.clone())
            .body(Body::empty())
            .unwrap();
        let status = crate::routes::app().oneshot(r).await.unwrap().status();
        assert!(matches!(status.as_u16(), 401 | 403), "{path} {status}");
    }

    let (_, v) = post(
        &pool,
        &raw,
        HOME,
        &[],
        &rpc("initialize", json!({"protocolVersion":"2025-06-18"})),
    )
    .await;
    assert_eq!(v["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(v["result"]["serverInfo"]["name"], "bgit");
    let (_, v) = post(
        &pool,
        &raw,
        HOME,
        &[],
        &rpc("initialize", json!({"protocolVersion":"1999-01-01"})),
    )
    .await;
    assert_eq!(v["result"]["protocolVersion"], VERSIONS[0]);
    let note = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    assert_eq!(post(&pool, &raw, HOME, &[], &note).await.0, 202);
    assert_eq!(post(&pool, &raw, HOME, &[], &json!([list])).await.0, 400);
    let old = [("mcp-protocol-version", "1999-01-01")];
    assert_eq!(post(&pool, &raw, HOME, &old, &list).await.0, 400);
    let (_, v) = post(&pool, &raw, HOME, &[], &rpc("resources/list", json!({}))).await;
    assert_eq!(v["error"]["code"], -32601);
    // Only tools the token may use are listed.
    let (_, v) = post(&pool, &raw, HOME, &[], &list).await;
    let names: Vec<&str> = v["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"get_issue")
            && !names.contains(&"create_issue")
            && !names.contains(&"get_file")
    );

    let used = sqlx::query!(
        r#"SELECT host(last_used_ip) AS ip FROM mcp_tokens WHERE id=$1 AND last_used_at IS NOT NULL"#,
        id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(used.ip.as_deref(), Some(HOME));
    for change in [
        "UPDATE mcp_tokens SET expires_at=now()-interval '1 second'",
        "UPDATE mcp_tokens SET expires_at=now()+interval '1 day'; UPDATE users SET state='blocked'",
    ] {
        sqlx::raw_sql(change).execute(&pool).await.unwrap();
        assert_eq!(post(&pool, &raw, HOME, &[], &list).await.0, 401, "{change}");
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn selections_limit_lists_paths_ids_writes_and_search(pool: PgPool) {
    let owner = signed_in(&pool, false, true).await;
    let other = signed_in(&pool, false, true).await;
    let mut projects = vec![];
    let mut groups = vec![];
    for path in ["first", "second", "third"] {
        let group = ns::create_group(&pool, owner.user_id, None, path.into(), path)
            .await
            .unwrap();
        groups.push(group.id);
        let project = ns::create_project(
            &pool,
            owner.user_id,
            group,
            "App".into(),
            "app",
            "private".into(),
        )
        .await
        .unwrap();
        projects.push(project.id);
    }
    let base = json!({"name":"Limited","permissions":["projects:read","variables:read","variables:write","issues:write","issues:read"],"allowed_ips":[HOME]});
    let mut input = base.clone();
    let selection = json!({"project_ids":[projects[2]], "group_ids":[groups[1]]});
    input["access"] = selection.clone();
    assert_eq!(
        rest(&pool, "POST", "/user/mcp/tokens", &other, input.clone())
            .await
            .0,
        404
    );
    let (status, issued) = rest(&pool, "POST", "/user/mcp/tokens", &owner, input.clone()).await;
    assert_eq!(status, 200, "{issued}");
    let raw = issued["token"].as_str().unwrap();
    let path = format!("/user/mcp/tokens/{}", issued["id"]);
    // Older clients editing unrelated fields must not reset the saved selection.
    assert_eq!(rest(&pool, "PUT", &path, &owner, base).await.0, 204);
    let (_, settings) = rest(&pool, "GET", "/user/mcp", &owner, Value::Null).await;
    assert_eq!(settings["tokens"][0]["access"], selection);
    // Pipelines need `pipelines:read`: the project list does not give their status away.
    sqlx::query(
        "INSERT INTO ci_pipelines(project_id,iid,ref,sha,source,status,info)
         SELECT id,1,default_branch,repeat('a',40),'push','failed','{}' FROM projects WHERE id=$1",
    )
    .bind(projects[2])
    .execute(&pool)
    .await
    .unwrap();
    let (status, listed) = rest(&pool, "GET", "/projects", &owner, Value::Null).await;
    assert_eq!(status, 200);
    let row = |rows: &Value| -> Value {
        let rows = rows.as_array().unwrap();
        rows.iter()
            .find(|p| p["id"] == projects[2])
            .unwrap()
            .clone()
    };
    assert_eq!(row(&listed)["last_pipeline"]["status"], "failed");
    let (text, failed) = tool(&pool, raw, "list_projects", json!({})).await;
    assert!(!failed, "{text}");
    let row = row(&serde_json::from_str(&text).unwrap());
    assert!(row.get("last_pipeline").is_none(), "{text}");
    for (name, id) in [("list_projects", projects[2]), ("list_groups", groups[1])] {
        let (text, failed) = tool(&pool, raw, name, json!({"per_page":1})).await;
        assert!(!failed, "{text}");
        let rows: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(rows[0]["id"], id, "{text}");
        assert_eq!(rows.as_array().unwrap().len(), 1);
    }
    for (name, args) in [
        ("get_project", json!({"project":"second/app"})),
        (
            "create_issue",
            json!({"project":projects[0],"title":"Blocked"}),
        ),
        ("list_group_variables", json!({"group":groups[2]})),
        (
            "delete_group_variable",
            json!({"group":"third","key":"SHARED"}),
        ),
        (
            "search_issues",
            json!({"search":"needle","project_id":"second/app"}),
        ),
    ] {
        let (text, failed) = tool(&pool, raw, name, args).await;
        assert!(failed && text.starts_with("404"), "{name}: {text}");
    }
    for (name, args) in [
        ("get_project", json!({"project":"third/app"})),
        ("get_project", json!({"project":projects[2]})),
        ("list_group_variables", json!({"group":"second"})),
        (
            "create_issue",
            json!({"project":"third/app","title":"Allowed"}),
        ),
    ] {
        let (text, failed) = tool(&pool, raw, name, args).await;
        assert!(!failed, "{name}: {text}");
    }
    use bigit_db::labels::{self, Owner};
    for (scope, title) in [
        (Owner::Group(groups[2]), "Inherited"),
        (Owner::Project(projects[2]), "Local"),
    ] {
        labels::create(&pool, scope, title, "#123456", "")
            .await
            .unwrap();
    }
    let (text, failed) = tool(&pool, raw, "list_labels", json!({"project":projects[2]})).await;
    assert!(
        !failed && text.contains("Local") && !text.contains("Inherited"),
        "{text}"
    );
    input["access"] = json!({"project_ids":[],"group_ids":[]});
    assert_eq!(
        rest(&pool, "PUT", &path, &owner, input.clone()).await.0,
        204
    );
    for name in ["list_projects", "list_groups"] {
        assert_eq!(
            tool(&pool, raw, name, json!({})).await,
            ("[]".into(), false)
        );
    }
    assert!(
        tool(&pool, raw, "get_project", json!({"project":projects[2]}))
            .await
            .1
    );
    input["access"] = json!({"project_ids":null,"group_ids":null});
    assert_eq!(rest(&pool, "PUT", &path, &owner, input).await.0, 204);
    assert!(
        !tool(&pool, raw, "get_project", json!({"project":projects[0]}))
            .await
            .1
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn tools_act_with_the_owners_access_and_the_tokens_permissions(pool: PgPool) {
    sqlx::query!("SELECT setval(pg_get_serial_sequence('projects','id'),99043,false)")
        .fetch_one(&pool)
        .await
        .unwrap();
    let boss = signed_in(&pool, false, true).await;
    let developer = signed_in(&pool, false, true).await;
    let guest = signed_in(&pool, false, true).await;
    let outsider = signed_in(&pool, true, true).await;
    let team = ns::create_group(&pool, boss.user_id, None, "Team".into(), "team")
        .await
        .unwrap();
    let id = ns::create_project(
        &pool,
        boss.user_id,
        team,
        "App".into(),
        "app",
        "private".into(),
    )
    .await
    .unwrap()
    .id;
    for (user, level) in [(&guest, 10), (&developer, 30)] {
        ns::add_member(&pool, boss.user_id, "project", id, user.user_id, level)
            .await
            .unwrap()
            .unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let _guard = storage::test_storage(id, dir.path());
    repo::initialize(
        dir.path(),
        id,
        Some(&repo::Seed {
            name: "App".into(),
            username: "Developer".into(),
            email: "dev@example.test".into(),
            gitignore: None,
            license: None,
            readme: true,
        }),
    )
    .unwrap();

    let all: Vec<&str> = tools::PERMISSIONS.iter().map(|p| p.key).collect();
    let (_, dev) = token(&pool, &developer, &all).await;
    let (_, low) = token(&pool, &guest, &all).await;
    // An administrator's token gives no administrator access.
    let (_, out) = token(&pool, &outsider, &all).await;
    let file = json!({"project":"team/app","path":"README.md"});
    assert_eq!(
        tool(&pool, &dev, "get_file", file.clone()).await,
        ("# App\n".into(), false)
    );
    for hidden in [&low, &out] {
        let (text, failed) = tool(&pool, hidden, "get_file", file.clone()).await;
        assert!(failed && text.starts_with("404"), "{text}");
    }
    let issue = json!({"project":"team/app","title":"From Claude","description":"Body"});
    let (text, failed) = tool(&pool, &dev, "create_issue", issue.clone()).await;
    assert!(!failed, "{text}");
    let created: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(created["author"]["id"], developer.user_id);
    assert!(!text.contains("_html"));
    assert!(tool(&pool, &out, "create_issue", issue.clone()).await.1);
    let (text, failed) = tool(
        &pool,
        &dev,
        "list_issues",
        json!({"project":id,"per_page":1}),
    )
    .await;
    assert!(!failed && text.contains("From Claude"));
    // Roles still count: a Developer may not do what needs a Maintainer.
    let (text, failed) = tool(
        &pool,
        &low,
        "create_branch",
        json!({"project":"team/app","name":"x","ref_name":"main"}),
    )
    .await;
    assert!(failed && text.starts_with("40"), "{text}");

    // Fewer permissions than the owner has.
    let (_, reader) = token(&pool, &developer, &["issues:read"]).await;
    let (text, failed) = tool(&pool, &reader, "create_issue", issue).await;
    assert!(failed && text.contains("issues:write"));
    assert!(tool(&pool, &reader, "get_file", file.clone()).await.1);
    assert!(
        !tool(
            &pool,
            &reader,
            "get_issue",
            json!({"project":"team/app","iid":1})
        )
        .await
        .1
    );
    let (text, failed) = tool(&pool, &reader, "get_issue", json!({"project":"team/app"})).await;
    assert!(failed && text.contains("iid"));

    // Losing access applies to the next call.
    sqlx::query!("DELETE FROM members WHERE user_id=$1", developer.user_id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(tool(&pool, &dev, "get_file", file).await.1);
    // Changing calls are audited with the token and the tool.
    let calls = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM audit_events WHERE action='mcp.call' AND actor_id=$1 AND details->>'tool'='create_issue'"#,
        developer.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(calls, 1);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn ci_variables_are_managed_without_showing_values(pool: PgPool) {
    master_key();
    let boss = signed_in(&pool, false, true).await;
    let maintainer = signed_in(&pool, false, true).await;
    let developer = signed_in(&pool, false, true).await;
    let admin = signed_in(&pool, true, true).await;
    let team = ns::create_group(&pool, boss.user_id, None, "Team".into(), "team")
        .await
        .unwrap();
    let id = ns::create_project(
        &pool,
        boss.user_id,
        team,
        "App".into(),
        "app",
        "private".into(),
    )
    .await
    .unwrap()
    .id;
    for (user, level) in [(&maintainer, 40), (&developer, 30)] {
        ns::add_member(&pool, boss.user_id, "project", id, user.user_id, level)
            .await
            .unwrap()
            .unwrap();
    }
    let variables = ["variables:read", "variables:write"];
    let (_, owner) = token(&pool, &boss, &variables).await;
    let (_, own) = token(&pool, &maintainer, &variables).await;
    let (_, dev) = token(&pool, &developer, &variables).await;
    let (_, hidden) = token(&pool, &admin, &variables).await;
    // Changing variables needs its own permission, not the one for pipelines.
    let (_, reader) = token(&pool, &boss, &["variables:read", "pipelines:write"]).await;
    let (_, pipelines) = token(&pool, &boss, &["pipelines:read", "pipelines:write"]).await;

    let secret = "hunter2-hunter2";
    let mut answers = String::new();
    let create = json!({"project":"team/app","key":"DEPLOY_KEY","value":secret,"masked":true,
        "environment_scope":"production"});
    let named = json!({"project":"team/app","key":"DEPLOY_KEY","environment_scope":"production"});
    for (who, status) in [(&dev, "403"), (&hidden, "404"), (&reader, "This token")] {
        for (name, input) in [
            ("create_project_variable", &create),
            ("update_project_variable", &named),
            ("delete_project_variable", &named),
        ] {
            let (text, failed) = tool(&pool, who, name, input.clone()).await;
            assert!(failed && text.starts_with(status), "{name}: {text}");
        }
    }
    let list = json!({"project":"team/app"});
    for (who, status) in [(&dev, "403"), (&hidden, "404"), (&pipelines, "This token")] {
        for name in ["list_project_variables", "list_inherited_variables"] {
            let (text, failed) = tool(&pool, who, name, list.clone()).await;
            assert!(failed && text.starts_with(status), "{name}: {text}");
        }
    }

    let (text, failed) = tool(&pool, &own, "create_project_variable", create.clone()).await;
    assert!(!failed, "{text}");
    answers.push_str(&text);
    let (text, failed) = tool(&pool, &own, "create_project_variable", create).await;
    assert!(failed && text.starts_with("409"), "{text}");
    // Without its scope another variable is meant.
    let (text, failed) = tool(
        &pool,
        &own,
        "update_project_variable",
        json!({"project":"team/app","key":"DEPLOY_KEY","value":"changed-changed"}),
    )
    .await;
    assert!(failed && text.starts_with("404"), "{text}");
    let stored = || async {
        sqlx::query_scalar!("SELECT value_enc FROM ci_variables WHERE key='DEPLOY_KEY'")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let before = stored().await;
    let mut change = named.clone();
    change["protected"] = json!(true);
    change["new_environment_scope"] = json!("staging");
    let (text, failed) = tool(&pool, &own, "update_project_variable", change).await;
    assert!(!failed, "{text}");
    answers.push_str(&text);
    assert_eq!(stored().await, before, "settings leave the value alone");
    let moved = json!({"project":id,"key":"DEPLOY_KEY","environment_scope":"staging"});
    let mut change = moved.clone();
    change["value"] = json!("hunter2-changed");
    let (text, failed) = tool(&pool, &own, "update_project_variable", change).await;
    assert!(!failed, "{text}");
    answers.push_str(&text);
    assert_ne!(stored().await, before);

    // Group variables need the role in the group.
    let shared = json!({"group":"team","key":"SHARED","value":secret});
    let (text, failed) = tool(&pool, &own, "create_group_variable", shared.clone()).await;
    assert!(failed && text.starts_with("40"), "{text}");
    let (text, failed) = tool(&pool, &owner, "create_group_variable", shared).await;
    assert!(!failed, "{text}");
    answers.push_str(&text);
    let (text, failed) = tool(
        &pool,
        &owner,
        "update_group_variable",
        json!({"group":"team","key":"SHARED","description":"For all"}),
    )
    .await;
    assert!(!failed, "{text}");
    answers.push_str(&text);
    let (text, _) = tool(&pool, &own, "list_project_variables", list.clone()).await;
    let listed: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["key"], "DEPLOY_KEY");
    assert_eq!(listed[0]["environment_scope"], "staging");
    assert_eq!(listed[0]["masked"], true);
    assert_eq!(listed[0]["protected"], true);
    answers.push_str(&text);
    let (text, _) = tool(&pool, &own, "list_inherited_variables", list.clone()).await;
    assert!(
        text.contains("SHARED") && text.contains("For all"),
        "{text}"
    );
    answers.push_str(&text);
    let (text, _) = tool(
        &pool,
        &owner,
        "list_group_variables",
        json!({"group":"team"}),
    )
    .await;
    assert!(text.contains("SHARED"), "{text}");
    answers.push_str(&text);
    let restricted = json!({"name":"Only the project","permissions":variables,"allowed_ips":[HOME],
        "access":{"project_ids":[id],"group_ids":[]}});
    let (_, issued) = rest(&pool, "POST", "/user/mcp/tokens", &boss, restricted).await;
    let raw = issued["token"].as_str().unwrap();
    assert_eq!(
        tool(&pool, raw, "list_inherited_variables", list.clone()).await,
        ("[]".into(), false)
    );
    assert!(!answers.contains("hunter2") && !answers.contains("\"value"));
    let audited =
        sqlx::query_scalar!(r#"SELECT string_agg(details::text,' ') AS "all!" FROM audit_events"#)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(audited.contains("DEPLOY_KEY") && audited.contains("update_project_variable"));
    assert!(!audited.contains("hunter2"));

    let (text, failed) = tool(&pool, &own, "delete_project_variable", moved).await;
    assert!(!failed, "{text}");
    let (text, failed) = tool(
        &pool,
        &owner,
        "delete_group_variable",
        json!({"group":"team","key":"SHARED"}),
    )
    .await;
    assert!(!failed, "{text}");
    // A long list continues with the cursor.
    sqlx::query!(
        "INSERT INTO ci_variables(scope_type,scope_id,key,value_enc,var_type,environment_scope)
         SELECT 'project',$1,'V'||n,'','env_var','*' FROM generate_series(1,101) n",
        id
    )
    .execute(&pool)
    .await
    .unwrap();
    let (text, _) = tool(&pool, &own, "list_project_variables", list).await;
    let first: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 100);
    let cursor: i64 = first["next_cursor"].as_str().unwrap().parse().unwrap();
    let (text, failed) = tool(
        &pool,
        &own,
        "list_project_variables",
        json!({"project":"team/app","cursor":cursor}),
    )
    .await;
    assert!(!failed, "{text}");
    let rest: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(rest.as_array().unwrap().len(), 1);
    assert_eq!(rest[0]["key"], "V101");
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn a_token_without_expiry_works_until_revoked(pool: PgPool) {
    let owner = signed_in(&pool, false, true).await;
    let list = rpc("tools/list", json!({}));
    // Omitted and null both mean "never expires".
    for input in [
        json!({"name":"Forever","permissions":["issues:read"],"allowed_ips":[HOME]}),
        json!({"name":"Forever","permissions":["issues:read"],"allowed_ips":[HOME],"expires_at":null}),
    ] {
        let (status, v) = rest(&pool, "POST", "/user/mcp/tokens", &owner, input).await;
        assert_eq!(status, 200, "{v}");
        let (id, raw) = (v["id"].as_i64().unwrap(), v["token"].as_str().unwrap());
        let (_, settings) = rest(&pool, "GET", "/user/mcp", &owner, Value::Null).await;
        let listed = settings["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == id)
            .unwrap();
        assert!(listed["expires_at"].is_null());
        assert_eq!(post(&pool, raw, HOME, &[], &list).await.0, 200);
        // The allowlist still applies.
        assert_eq!(post(&pool, raw, "198.51.100.9", &[], &list).await.0, 403);
        // No expiry reminder is queued for it.
        let reminders = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM jobs WHERE payload->>'event'='mcp_token_expiry'
            AND (payload->>'token_id')::bigint=$1"#,
            id
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(reminders, 0);
        let one = format!("/user/mcp/tokens/{id}");
        let (status, _) = rest(&pool, "DELETE", &one, &owner, Value::Null).await;
        assert_eq!(status, 204);
        assert_eq!(post(&pool, raw, HOME, &[], &list).await.0, 401);
    }
    // A malformed date is still refused.
    let bad =
        json!({"name":"x","permissions":["issues:read"],"allowed_ips":[HOME],"expires_at":""});
    assert_eq!(
        rest(&pool, "POST", "/user/mcp/tokens", &owner, bad).await.0,
        400
    );
}

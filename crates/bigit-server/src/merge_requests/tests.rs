//! Merge requests against real bare repositories and a real Postgres: the authorization
//! matrix for every endpoint, the lifecycle with versions and re-traced positions, the
//! three merge methods with protection, approvals and signed-commit rules, concurrent
//! merges, conflicts and rebase, suggestions, `Closes #` and reference rendering.
use crate::{
    authorization_tests::request,
    identity::tests::{TestSession, signed_in},
    refs::storage,
};
use axum::{body::to_bytes, http::StatusCode};
use bigit_core::refs::ZERO;
use bigit_db::{PgPool, namespaces as ns};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path as FsPath, PathBuf},
    process::Stdio,
};

async fn call(
    pool: &PgPool,
    method: &str,
    path: &str,
    session: Option<&TestSession>,
    input: Value,
) -> (StatusCode, Value) {
    let response = request(pool, method, path, session, None, input).await;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 24).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn ok(pool: &PgPool, method: &str, path: &str, s: &TestSession, input: Value) -> Value {
    let (status, value) = call(pool, method, path, Some(s), input).await;
    assert!(status.is_success(), "{method} {path}: {status} {value}");
    value
}

async fn status(
    pool: &PgPool,
    method: &str,
    path: &str,
    s: Option<&TestSession>,
    input: Value,
) -> u16 {
    call(pool, method, path, s, input).await.0.as_u16()
}

// ---------------------------------------------------------------------------------------
// Git fixtures.

fn git(root: &FsPath, args: &[&str]) -> String {
    let result = bigit_git::repo::command(root)
        .env("GIT_AUTHOR_NAME", "Contributor")
        .env("GIT_AUTHOR_EMAIL", "contributor@example.test")
        .env("GIT_COMMITTER_NAME", "Contributor")
        .env("GIT_COMMITTER_EMAIL", "contributor@example.test")
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

fn piped(root: &FsPath, args: &[&str], input: &[u8]) -> String {
    let mut child = bigit_git::repo::command(root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A commit whose tree holds exactly `files` (flat names).
fn commit(root: &FsPath, parents: &[&str], files: &[(&str, &str)], message: &str) -> String {
    let mut listing = String::new();
    for (name, content) in files {
        let blob = piped(root, &["hash-object", "-w", "--stdin"], content.as_bytes());
        listing.push_str(&format!("100644 blob {blob}\t{name}\n"));
    }
    let tree = piped(root, &["mktree"], listing.as_bytes());
    let mut args = vec!["commit-tree", tree.as_str(), "-m", message];
    for p in parents {
        args.push("-p");
        args.push(p);
    }
    git(root, &args)
}

fn set_branch(root: &FsPath, branch: &str, sha: &str) {
    git(root, &["update-ref", &format!("refs/heads/{branch}"), sha]);
}

fn head(root: &FsPath, branch: &str) -> Option<String> {
    let out = bigit_git::repo::command(root)
        .args([
            "rev-parse",
            "--verify",
            "-q",
            &format!("refs/heads/{branch}"),
        ])
        .output()
        .unwrap();
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).unwrap().trim().to_owned())
}

const APP: &str = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n";

struct Fixture {
    owner: TestSession,
    guest: TestSession,
    reporter: TestSession,
    developer: TestSession,
    maintainer: TestSession,
    outsider: TestSession,
    id: i64,
    base: String,
    root: PathBuf,
    /// `main`'s first commit.
    initial: String,
    _storage: storage::TestStorage,
    _tmp: tempfile::TempDir,
}

/// A private project with group members of every role and `main` at one commit.
async fn fixture(pool: &PgPool, project_id: i64) -> Fixture {
    sqlx::query!(
        "SELECT setval(pg_get_serial_sequence('projects','id'),$1,false)",
        project_id
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let owner = signed_in(pool, false, false).await;
    let guest = signed_in(pool, false, false).await;
    let reporter = signed_in(pool, false, false).await;
    let developer = signed_in(pool, false, false).await;
    let maintainer = signed_in(pool, false, false).await;
    let outsider = signed_in(pool, false, false).await;
    let group = ns::create_group(pool, owner.user_id, None, "Team".into(), "team")
        .await
        .unwrap();
    let group_id = group.id;
    let project = ns::create_project(
        pool,
        owner.user_id,
        group,
        "App".into(),
        "app",
        "private".into(),
    )
    .await
    .unwrap();
    assert_eq!(project.id, project_id);
    for (user, level) in [
        (&guest, 10),
        (&reporter, 20),
        (&developer, 30),
        (&maintainer, 40),
    ] {
        ns::add_member(pool, owner.user_id, "group", group_id, user.user_id, level)
            .await
            .unwrap()
            .unwrap();
    }
    let tmp = tempfile::tempdir().unwrap();
    let guard = storage::test_storage(project_id, tmp.path());
    let root = storage::root(project_id).unwrap();
    let initial = commit(
        &root,
        &[],
        &[("app.txt", APP), ("README.md", "# App\n")],
        "Initial",
    );
    set_branch(&root, "main", &initial);
    Fixture {
        base: format!("/projects/{project_id}"),
        id: project_id,
        owner,
        guest,
        reporter,
        developer,
        maintainer,
        outsider,
        root,
        initial,
        _storage: guard,
        _tmp: tmp,
    }
}

impl Fixture {
    /// A branch off `main` changing `l2` to `L2`.
    fn feature(&self, branch: &str) -> String {
        let main = head(&self.root, "main").unwrap();
        let sha = commit(
            &self.root,
            &[&main],
            &[
                ("app.txt", &APP.replace("l2\n", "L2\n")),
                ("README.md", "# App\n"),
            ],
            &format!("Change {branch}"),
        );
        set_branch(&self.root, branch, &sha);
        sha
    }

    async fn open(&self, pool: &PgPool, s: &TestSession, source: &str, extra: Value) -> Value {
        let mut input = json!({"source_branch":source,"target_branch":"main","title":format!("Merge {source}")});
        if let Value::Object(more) = extra {
            input.as_object_mut().unwrap().extend(more);
        }
        ok(
            pool,
            "POST",
            &format!("{}/merge_requests", self.base),
            s,
            input,
        )
        .await
    }

    fn mr(&self, iid: i64) -> String {
        format!("{}/merge_requests/{iid}", self.base)
    }

    /// Push `new` to `branch` as `user` through the push policy and post-receive.
    async fn push(&self, pool: &PgPool, user: &TestSession, branch: &str, new: &str) {
        let old = head(&self.root, branch).unwrap_or_else(|| ZERO.to_owned());
        crate::refs::apply(
            pool,
            user.user_id,
            self.id,
            bigit_git::merge::RefUpdate {
                ref_name: format!("refs/heads/{branch}"),
                old_sha: old,
                new_sha: new.to_owned(),
            },
            crate::refs::Policy::Push,
        )
        .await
        .unwrap();
    }

    async fn protect(&self, pool: &PgPool, rule: Value) {
        ok(
            pool,
            "POST",
            &format!("{}/protected_refs", self.base),
            &self.owner,
            rule,
        )
        .await;
    }
}

fn rule(merge: i16, approvals: i32, signed: bool) -> Value {
    json!({"kind":"branch","pattern":"main","push_access_level":40,"merge_access_level":merge,
           "allow_force_push":false,"allow_delete":false,"require_signed_commits":signed,
           "required_approvals":approvals,"code_owner_approval":false})
}

/// Anonymous and outsiders get 404, `below` gets `denied`, `allowed` succeeds.
#[allow(clippy::too_many_arguments)]
async fn matrix(
    pool: &PgPool,
    f: &Fixture,
    method: &str,
    path: &str,
    input: Value,
    below: (&TestSession, u16),
    allowed: &TestSession,
) -> Value {
    for s in [None, Some(&f.outsider)] {
        assert_eq!(
            status(pool, method, path, s, input.clone()).await,
            404,
            "{method} {path} without access"
        );
    }
    assert_eq!(
        status(pool, method, path, Some(below.0), input.clone()).await,
        below.1,
        "{method} {path} below the lowest role"
    );
    ok(pool, method, path, allowed, input).await
}

fn line_code(changes: &Value, new_line: u32) -> String {
    changes["files"][0]["hunks"][0]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["new_line"] == new_line && l["type"] != "old")
        .unwrap()["line_code"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn position(mr: &Value, path: &str, old: Option<u32>, new: Option<u32>) -> Value {
    let refs = &mr["diff_refs"];
    json!({"base_sha":refs["base_sha"],"start_sha":refs["start_sha"],"head_sha":refs["head_sha"],
           "old_path":path,"new_path":path,"old_line":old,"new_line":new})
}

// ---------------------------------------------------------------------------------------
// Authorization.

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn merge_request_endpoint_matrix(pool: PgPool) {
    let f = fixture(&pool, 99101).await;
    f.feature("feature");
    let list = format!("{}/merge_requests", f.base);
    let create = json!({"source_branch":"feature","target_branch":"main","title":"Feature"});
    // Reading needs Reporter: guests see nothing (404); creating needs Developer.
    matrix(
        &pool,
        &f,
        "GET",
        &list,
        Value::Null,
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    let mr = matrix(
        &pool,
        &f,
        "POST",
        &list,
        create,
        (&f.reporter, 403),
        &f.developer,
    )
    .await;
    assert_eq!(mr["iid"], 1);
    assert_eq!(mr["state"], "opened");
    let path = f.mr(1);
    for read in [
        path.clone(),
        format!("{path}/versions"),
        format!("{path}/commits"),
        format!("{path}/changes"),
        format!("{path}/changes/file?old_path=app.txt&new_path=app.txt"),
        format!("{path}/approvals"),
        format!("{path}/mergeability"),
        format!("{path}/closes_issues"),
        format!("{path}/discussions"),
        format!("{path}/reactions"),
    ] {
        matrix(
            &pool,
            &f,
            "GET",
            &read,
            Value::Null,
            (&f.guest, 404),
            &f.reporter,
        )
        .await;
    }
    for s in [None, Some(&f.outsider), Some(&f.guest)] {
        assert_eq!(
            status(&pool, "GET", &format!("{path}/raw_diffs"), s, Value::Null).await,
            404
        );
    }
    let raw = request(
        &pool,
        "GET",
        &format!("{path}/raw_diffs"),
        Some(&f.reporter),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(raw.status(), 200);
    assert!(
        raw.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/plain")
    );
    matrix(
        &pool,
        &f,
        "PUT",
        &format!("{path}/files_viewed"),
        json!({"files":[{"path":"app.txt","viewed":true}]}),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    // Comments: Reporter+ (they can read); notes are edited by their author or Maintainer.
    let thread = matrix(
        &pool,
        &f,
        "POST",
        &format!("{path}/discussions"),
        json!({"body":"Looks good"}),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    let discussion = thread["id"].as_i64().unwrap();
    let note = thread["notes"][0]["id"].as_i64().unwrap();
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{path}/notes"),
        json!({"body":"A comment"}),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{path}/discussions/{discussion}/notes"),
        json!({"body":"A reply"}),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    matrix(
        &pool,
        &f,
        "PATCH",
        &format!("{path}/notes/{note}"),
        json!({"body":"Edited"}),
        (&f.developer, 403),
        &f.reporter,
    )
    .await;
    matrix(
        &pool,
        &f,
        "PUT",
        &format!("{path}/discussions/{discussion}/resolve"),
        json!({"resolved":true}),
        (&f.reporter, 403),
        &f.developer,
    )
    .await;
    for reactions in [
        format!("{path}/reactions"),
        format!("{path}/notes/{note}/reactions"),
    ] {
        matrix(
            &pool,
            &f,
            "POST",
            &reactions,
            json!({"name":"thumbsup"}),
            (&f.guest, 404),
            &f.reporter,
        )
        .await;
        matrix(
            &pool,
            &f,
            "GET",
            &reactions,
            Value::Null,
            (&f.guest, 404),
            &f.reporter,
        )
        .await;
        for s in [None, Some(&f.outsider), Some(&f.guest)] {
            assert_eq!(
                status(
                    &pool,
                    "DELETE",
                    &format!("{reactions}?name=thumbsup"),
                    s,
                    Value::Null
                )
                .await,
                404
            );
        }
        let (got, _) = call(
            &pool,
            "DELETE",
            &format!("{reactions}?name=thumbsup"),
            Some(&f.reporter),
            Value::Null,
        )
        .await;
        assert!(got.is_success());
    }
    // Editing: the author or Developer+; a Reporter who is not the author may not.
    matrix(
        &pool,
        &f,
        "PATCH",
        &path,
        json!({"title":"Feature (edited)"}),
        (&f.reporter, 403),
        &f.developer,
    )
    .await;
    // Approving: Developer+ other than the author.
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{path}/approve"),
        Value::Null,
        (&f.reporter, 403),
        &f.maintainer,
    )
    .await;
    assert_eq!(
        status(
            &pool,
            "POST",
            &format!("{path}/approve"),
            Some(&f.developer),
            Value::Null
        )
        .await,
        403,
        "authors cannot approve"
    );
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{path}/unapprove"),
        Value::Null,
        (&f.developer, 404),
        &f.maintainer,
    )
    .await;
    // Rebase and suggestions need push access.
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{path}/rebase"),
        Value::Null,
        (&f.reporter, 403),
        &f.developer,
    )
    .await;
    for s in [None, Some(&f.outsider), Some(&f.guest)] {
        assert_eq!(
            status(
                &pool,
                "POST",
                &format!("{path}/suggestions/{note}/apply"),
                s,
                json!({})
            )
            .await,
            404
        );
        assert_eq!(
            status(
                &pool,
                "POST",
                &format!("{path}/suggestions/batch_apply"),
                s,
                json!({"note_ids":[note]})
            )
            .await,
            404
        );
    }
    assert_eq!(
        status(
            &pool,
            "POST",
            &format!("{path}/suggestions/{note}/apply"),
            Some(&f.reporter),
            json!({})
        )
        .await,
        403
    );
    assert_eq!(
        status(
            &pool,
            "POST",
            &format!("{path}/suggestions/batch_apply"),
            Some(&f.reporter),
            json!({"note_ids":[note]})
        )
        .await,
        403
    );
    // Merging: Developer+ without protection; guests and outsiders see nothing.
    let merged = matrix(
        &pool,
        &f,
        "PUT",
        &format!("{path}/merge"),
        json!({}),
        (&f.reporter, 403),
        &f.developer,
    )
    .await;
    assert_eq!(merged["state"], "merged");
    // Deleting notes: the author or Maintainer+.
    matrix(
        &pool,
        &f,
        "DELETE",
        &format!("{path}/notes/{note}"),
        Value::Null,
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn personal_access_token_scopes(pool: PgPool) {
    let f = fixture(&pool, 99102).await;
    f.feature("feature");
    f.open(&pool, &f.developer, "feature", json!({})).await;
    let expires = (time::OffsetDateTime::now_utc() + time::Duration::days(1)).unix_timestamp();
    let mut tokens = Vec::new();
    for scope in ["read_api", "api", "read_repository"] {
        use secrecy::ExposeSecret;
        let raw = crate::tokens::issue_secret("bgt_").unwrap();
        let raw = raw.expose_secret().to_owned();
        bigit_db::tokens::issue(
            &pool,
            f.developer.user_id,
            "t",
            &[scope.to_owned()],
            expires,
            &raw[..8],
            &bigit_crypto::digest(&raw),
        )
        .await
        .unwrap()
        .unwrap();
        tokens.push(raw);
    }
    let send = |method: &'static str, path: String, token: String| {
        let pool = pool.clone();
        async move {
            request(
                &pool,
                method,
                &path,
                None,
                Some(&token),
                json!({"body":"Via token"}),
            )
            .await
            .status()
        }
    };
    let notes = format!("{}/notes", f.mr(1));
    assert_eq!(send("GET", f.mr(1), tokens[0].clone()).await, 200);
    assert_eq!(send("POST", notes.clone(), tokens[0].clone()).await, 403);
    assert_eq!(send("POST", notes, tokens[1].clone()).await, 200);
    assert_eq!(send("GET", f.mr(1), tokens[2].clone()).await, 403);
}

// ---------------------------------------------------------------------------------------
// Lifecycle, versions and positions.

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn lifecycle_versions_and_retraced_positions(pool: PgPool) {
    let f = fixture(&pool, 99103).await;
    let first = f.feature("feature");
    // Unknown branches and empty diffs are rejected; duplicates conflict.
    let list = format!("{}/merge_requests", f.base);
    assert_eq!(
        status(
            &pool,
            "POST",
            &list,
            Some(&f.developer),
            json!({"source_branch":"nope","target_branch":"main","title":"x"})
        )
        .await,
        400
    );
    assert_eq!(
        status(
            &pool,
            "POST",
            &list,
            Some(&f.developer),
            json!({"source_branch":"main","target_branch":"main","title":"x"})
        )
        .await,
        400
    );
    set_branch(&f.root, "same", &f.initial);
    assert_eq!(
        status(
            &pool,
            "POST",
            &list,
            Some(&f.developer),
            json!({"source_branch":"same","target_branch":"main","title":"x"})
        )
        .await,
        422
    );
    let mr = f
        .open(
            &pool,
            &f.developer,
            "feature",
            json!({"title":"Draft: Feature","reviewer_ids":[f.maintainer.user_id]}),
        )
        .await;
    assert_eq!(mr["draft"], true);
    assert_eq!(mr["sha"], first);
    assert_eq!(mr["diff_refs"]["base_sha"], f.initial);
    assert_eq!(
        status(
            &pool,
            "POST",
            &list,
            Some(&f.developer),
            json!({"source_branch":"feature","target_branch":"main","title":"Again"})
        )
        .await,
        409
    );
    // Any reader can add a to-do by hand; a Guest cannot read merge requests.
    let todo = format!("{list}/1/todo");
    for s in [None, Some(&f.outsider), Some(&f.guest)] {
        for method in ["GET", "POST", "DELETE"] {
            assert_eq!(status(&pool, method, &todo, s, Value::Null).await, 404);
        }
    }
    for (method, pending) in [("POST", true), ("GET", true), ("DELETE", false)] {
        assert_eq!(
            ok(&pool, method, &todo, &f.reporter, Value::Null).await["pending"],
            pending
        );
    }
    // The reviewer got a to-do.
    let todos = ok(&pool, "GET", "/todos", &f.maintainer, Value::Null).await;
    assert_eq!(todos[0]["target_type"], "mr");
    assert_eq!(todos[0]["action_name"], "review_requested");
    // Changes carry line codes; a diff note must name a line of a version's diff.
    let changes = ok(
        &pool,
        "GET",
        &format!("{}/changes", f.mr(1)),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(changes["files"][0]["new_path"], "app.txt");
    assert_eq!(changes["files"][0]["additions"], 1);
    let threads = format!("{}/discussions", f.mr(1));
    for bad in [
        position(&mr, "app.txt", None, Some(9)),    // not in the diff
        position(&mr, "../app.txt", None, Some(2)), // invalid path
        position(&mr, "other.txt", None, Some(2)),  // not changed
        json!({"base_sha":f.initial,"start_sha":f.initial,"head_sha":f.initial,
               "old_path":"app.txt","new_path":"app.txt","new_line":2}), // no such version
    ] {
        assert_eq!(
            status(
                &pool,
                "POST",
                &threads,
                Some(&f.reporter),
                json!({"body":"x","position":bad})
            )
            .await,
            400,
            "{bad}"
        );
    }
    let on_added = ok(
        &pool,
        "POST",
        &threads,
        &f.reporter,
        json!({"body":"About L2","position":position(&mr, "app.txt", None, Some(2))}),
    )
    .await;
    assert_eq!(
        on_added["notes"][0]["position"]["line_code"],
        line_code(&changes, 2)
    );
    let on_context = ok(
        &pool,
        "POST",
        &threads,
        &f.reporter,
        json!({"body":"About l4","position":position(&mr, "app.txt", Some(4), Some(4))}),
    )
    .await;
    // Multi-line comments (MR-3): from l1 down to the added L2.
    let ranged = |start: Value, end: Value, anchor_new: u32| {
        let mut p = position(&mr, "app.txt", None, Some(anchor_new));
        p["line_range"] = json!({"start": start, "end": end});
        json!({"body":"About l1-L2","position":p})
    };
    for bad in [
        // The end is not the position's line.
        ranged(json!({"old_line":1,"new_line":1}), json!({"new_line":3}), 2),
        // The start comes after the end.
        ranged(json!({"old_line":4,"new_line":4}), json!({"new_line":2}), 2),
        // The start is not in the diff.
        ranged(json!({"old_line":9,"new_line":9}), json!({"new_line":2}), 2),
    ] {
        assert_eq!(
            status(&pool, "POST", &threads, Some(&f.reporter), bad.clone()).await,
            400,
            "{bad}"
        );
    }
    // Unknown fields are refused by the JSON extractor.
    let unknown = ranged(
        json!({"old_line":1,"new_line":1,"x":1}),
        json!({"new_line":2}),
        2,
    );
    assert_eq!(
        status(&pool, "POST", &threads, Some(&f.reporter), unknown).await,
        422
    );
    let on_range = ok(
        &pool,
        "POST",
        &threads,
        &f.reporter,
        ranged(json!({"old_line":1,"new_line":1}), json!({"new_line":2}), 2),
    )
    .await;
    let range = &on_range["notes"][0]["position"]["line_range"];
    assert_eq!(range["start"]["old_line"], 1);
    assert_eq!(range["start"]["type"], Value::Null);
    assert_eq!(range["end"]["new_line"], 2);
    assert_eq!(range["end"]["type"], "new");
    assert_eq!(range["end"]["line_code"], line_code(&changes, 2));
    // Push: a line above moves the added line down; l4 is rewritten.
    let pushed = commit(
        &f.root,
        &[&first],
        &[
            (
                "app.txt",
                &format!(
                    "l0\n{}",
                    APP.replace("l2\n", "L2\n").replace("l4\n", "L4\n")
                ),
            ),
            ("README.md", "# App\n"),
        ],
        "Second",
    );
    f.push(&pool, &f.developer, "feature", &pushed).await;
    let versions = ok(
        &pool,
        "GET",
        &format!("{}/versions", f.mr(1)),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(versions.as_array().unwrap().len(), 2);
    assert_eq!(versions[0]["head_commit_sha"], pushed);
    let updated = ok(&pool, "GET", &f.mr(1), &f.reporter, Value::Null).await;
    assert_eq!(updated["sha"], pushed);
    let all = ok(&pool, "GET", &threads, &f.reporter, Value::Null).await;
    let find = |id: &Value| {
        all.as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"] == *id)
            .unwrap()
            .clone()
    };
    let moved = find(&on_added["id"]);
    assert_eq!(moved["notes"][0]["position"]["new_line"], 3);
    let moved_range = find(&on_range["id"]);
    assert_eq!(moved_range["notes"][0]["position"]["new_line"], 3);
    let traced = &moved_range["notes"][0]["position"]["line_range"];
    assert!(
        traced.is_null() || traced["end"]["new_line"] == 3,
        "{traced}"
    );
    assert_eq!(moved["notes"][0]["position"]["head_sha"], pushed);
    assert_eq!(moved["outdated"], false);
    assert_eq!(find(&on_context["id"])["outdated"], true);
    assert!(
        all.as_array()
            .unwrap()
            .iter()
            .any(|d| d["notes"][0]["system"] == true
                && d["notes"][0]["body"]
                    .as_str()
                    .unwrap()
                    .contains("added 1 commit")),
        "{all}"
    );
    // Comparing versions and the commit list.
    let v_old = versions[1]["id"].as_i64().unwrap();
    let between = ok(
        &pool,
        "GET",
        &format!("{}/changes?start_version_id={v_old}", f.mr(1)),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(between["diff_refs"]["base_sha"], first);
    let commits = ok(
        &pool,
        "GET",
        &format!("{}/commits", f.mr(1)),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(commits.as_array().unwrap().len(), 2);
    assert_eq!(commits[0]["id"], pushed);
    // Draft blocks merging; marking ready, closing and reopening.
    let check = ok(
        &pool,
        "GET",
        &format!("{}/mergeability", f.mr(1)),
        &f.developer,
        Value::Null,
    )
    .await;
    assert_eq!(check["detailed_merge_status"], "draft_status");
    assert_eq!(
        status(
            &pool,
            "PUT",
            &format!("{}/merge", f.mr(1)),
            Some(&f.developer),
            json!({})
        )
        .await,
        422
    );
    let ready = ok(
        &pool,
        "PATCH",
        &f.mr(1),
        &f.developer,
        json!({"draft":false}),
    )
    .await;
    assert_eq!(ready["title"], "Feature");
    let closed = ok(
        &pool,
        "PATCH",
        &f.mr(1),
        &f.developer,
        json!({"state_event":"close"}),
    )
    .await;
    assert_eq!(closed["state"], "closed");
    let reopened = ok(
        &pool,
        "PATCH",
        &f.mr(1),
        &f.developer,
        json!({"state_event":"reopen"}),
    )
    .await;
    assert_eq!(reopened["state"], "opened");
    // Filters.
    let drafts = ok(
        &pool,
        "GET",
        &format!("{list}?draft=true"),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert!(drafts.as_array().unwrap().is_empty());
    let mine = ok(
        &pool,
        "GET",
        &format!("{list}?reviewer_id={}", f.maintainer.user_id),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(mine.as_array().unwrap().len(), 1);
    // Unresolved threads block merging (the project requires resolved threads).
    let check = ok(
        &pool,
        "GET",
        &format!("{}/mergeability", f.mr(1)),
        &f.developer,
        Value::Null,
    )
    .await;
    assert_eq!(check["detailed_merge_status"], "discussions_not_resolved");
}

// ---------------------------------------------------------------------------------------
// Merging.

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn merge_commit_squash_and_fast_forward(pool: PgPool) {
    let f = fixture(&pool, 99104).await;
    // Merge commit, removing the source branch.
    let one = f.feature("one");
    f.open(
        &pool,
        &f.developer,
        "one",
        json!({"remove_source_branch":true}),
    )
    .await;
    let check = ok(
        &pool,
        "GET",
        &format!("{}/mergeability", f.mr(1)),
        &f.developer,
        Value::Null,
    )
    .await;
    assert_eq!(check["mergeable"], true, "{check}");
    assert_eq!(check["sha"], one);
    // A stale `sha` is a conflict.
    assert_eq!(
        status(
            &pool,
            "PUT",
            &format!("{}/merge", f.mr(1)),
            Some(&f.developer),
            json!({"sha":f.initial})
        )
        .await,
        409
    );
    let merged = ok(
        &pool,
        "PUT",
        &format!("{}/merge", f.mr(1)),
        &f.developer,
        json!({"sha":one}),
    )
    .await;
    assert_eq!(merged["state"], "merged");
    assert_eq!(merged["merged_by"]["id"], f.developer.user_id);
    let main = head(&f.root, "main").unwrap();
    assert_eq!(merged["merge_commit_sha"], main);
    let parents = git(&f.root, &["rev-list", "--parents", "-n", "1", &main]);
    assert_eq!(
        parents.split(' ').count(),
        3,
        "a merge commit has two parents"
    );
    assert!(
        git(&f.root, &["log", "-1", "--format=%B", &main]).contains("See merge request team/app!1")
    );
    assert_eq!(head(&f.root, "one"), None, "source branch removed");
    assert_eq!(
        status(
            &pool,
            "PUT",
            &format!("{}/merge", f.mr(1)),
            Some(&f.developer),
            json!({})
        )
        .await,
        409
    );
    let audited = sqlx::query_scalar!(
        "SELECT count(*) AS \"n!\" FROM audit_events WHERE action='merge_request.merge' AND actor_id=$1",
        f.developer.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audited, 1);

    // Squash: one commit authored by the MR author, committed by the merger.
    let base = head(&f.root, "main").unwrap();
    let a = commit(
        &f.root,
        &[&base],
        &[("app.txt", APP), ("README.md", "# App\n"), ("a.txt", "a\n")],
        "A",
    );
    let b = commit(
        &f.root,
        &[&a],
        &[
            ("app.txt", APP),
            ("README.md", "# App\n"),
            ("a.txt", "a\n"),
            ("b.txt", "b\n"),
        ],
        "B",
    );
    set_branch(&f.root, "two", &b);
    f.open(&pool, &f.developer, "two", json!({"squash":true}))
        .await;
    let squashed = ok(
        &pool,
        "PUT",
        &format!("{}/merge", f.mr(2)),
        &f.maintainer,
        json!({"squash_commit_message":"Squashed"}),
    )
    .await;
    let main = head(&f.root, "main").unwrap();
    assert_eq!(squashed["merge_commit_sha"], main);
    assert_eq!(
        git(&f.root, &["rev-list", "--parents", "-n", "1", &main])
            .split(' ')
            .count(),
        2
    );
    assert_eq!(
        git(&f.root, &["log", "-1", "--format=%B", &main]),
        "Squashed"
    );
    assert_eq!(git(&f.root, &["rev-parse", &format!("{main}^")]), base);
    assert_eq!(
        git(&f.root, &["rev-parse", &format!("{main}^{{tree}}")]),
        git(&f.root, &["rev-parse", &format!("{b}^{{tree}}")])
    );
    let names = git(&f.root, &["log", "-1", "--format=%an|%cn", &main]);
    let (author, committer) = names.split_once('|').unwrap();
    assert_ne!(
        author, committer,
        "author is the MR author, committer the merger"
    );
    assert_eq!(
        head(&f.root, "two").as_deref(),
        Some(b.as_str()),
        "kept unless asked"
    );

    // Fast-forward only: the target moves to the source head.
    sqlx::query!("UPDATE projects SET merge_method='ff' WHERE id=$1", f.id)
        .execute(&pool)
        .await
        .unwrap();
    let main = head(&f.root, "main").unwrap();
    let c = commit(
        &f.root,
        &[&main],
        &[("app.txt", APP), ("README.md", "# App\n"), ("c.txt", "c\n")],
        "C",
    );
    set_branch(&f.root, "three", &c);
    f.open(&pool, &f.developer, "three", json!({})).await;
    let ff = ok(
        &pool,
        "PUT",
        &format!("{}/merge", f.mr(3)),
        &f.developer,
        json!({}),
    )
    .await;
    assert_eq!(head(&f.root, "main").unwrap(), c);
    assert_eq!(ff["merge_commit_sha"], c);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn protected_merge_level_approvals_and_signed_commits(pool: PgPool) {
    let f = fixture(&pool, 99105).await;
    f.protect(&pool, rule(40, 1, false)).await;
    let source = f.feature("feature");
    f.open(&pool, &f.developer, "feature", json!({})).await;
    let merge = format!("{}/merge", f.mr(1));
    // Below the merge level.
    let check = ok(
        &pool,
        "GET",
        &format!("{}/mergeability", f.mr(1)),
        &f.developer,
        Value::Null,
    )
    .await;
    assert_eq!(check["user_can_merge"], false);
    assert_eq!(
        status(&pool, "PUT", &merge, Some(&f.developer), json!({})).await,
        403
    );
    // Not approved yet.
    let approvals = ok(
        &pool,
        "GET",
        &format!("{}/approvals", f.mr(1)),
        &f.maintainer,
        Value::Null,
    )
    .await;
    assert_eq!(approvals["approvals_required"], 1);
    assert_eq!(approvals["approvals_left"], 1);
    assert_eq!(
        status(&pool, "PUT", &merge, Some(&f.maintainer), json!({})).await,
        422
    );
    // An approval for an outdated head is refused.
    assert_eq!(
        status(
            &pool,
            "POST",
            &format!("{}/approve?sha={}", f.mr(1), f.initial),
            Some(&f.maintainer),
            Value::Null
        )
        .await,
        409
    );
    let approved = ok(
        &pool,
        "POST",
        &format!("{}/approve?sha={source}", f.mr(1)),
        &f.maintainer,
        Value::Null,
    )
    .await;
    assert_eq!(approved["approved"], true);
    assert_eq!(approved["user_has_approved"], true);
    assert_eq!(
        status(
            &pool,
            "POST",
            &format!("{}/approve", f.mr(1)),
            Some(&f.maintainer),
            Value::Null
        )
        .await,
        409
    );
    // A push resets approvals (the project default).
    let pushed = commit(
        &f.root,
        &[&source],
        &[
            ("app.txt", &APP.replace("l2\n", "L2!\n")),
            ("README.md", "# App\n"),
        ],
        "More",
    );
    f.push(&pool, &f.developer, "feature", &pushed).await;
    let approvals = ok(
        &pool,
        "GET",
        &format!("{}/approvals", f.mr(1)),
        &f.maintainer,
        Value::Null,
    )
    .await;
    assert_eq!(approvals["approvals_left"], 1);
    ok(
        &pool,
        "POST",
        &format!("{}/approve", f.mr(1)),
        &f.maintainer,
        Value::Null,
    )
    .await;
    // Direct pushes stay blocked by required approvals; the merge passes the policy.
    let merged = ok(&pool, "PUT", &merge, &f.maintainer, json!({})).await;
    assert_eq!(merged["state"], "merged");

    // Signed commits required: the unsigned source commit is refused at merge time.
    sqlx::query!("UPDATE protected_refs SET require_signed_commits=true, required_approvals=0 WHERE project_id=$1", f.id)
        .execute(&pool)
        .await
        .unwrap();
    f.feature("unsigned");
    f.open(&pool, &f.developer, "unsigned", json!({})).await;
    let before = head(&f.root, "main");
    for squash in [false, true] {
        assert_eq!(
            status(
                &pool,
                "PUT",
                &format!("{}/merge", f.mr(2)),
                Some(&f.maintainer),
                json!({"squash":squash})
            )
            .await,
            403
        );
    }
    assert_eq!(head(&f.root, "main"), before);
    let mr = ok(&pool, "GET", &f.mr(2), &f.maintainer, Value::Null).await;
    assert_eq!(mr["state"], "opened", "a refused merge releases the lock");
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn simultaneous_merges_one_wins(pool: PgPool) {
    let f = fixture(&pool, 99106).await;
    f.feature("feature");
    f.open(&pool, &f.developer, "feature", json!({})).await;
    let merge = format!("{}/merge", f.mr(1));
    let (a, b) = tokio::join!(
        call(&pool, "PUT", &merge, Some(&f.developer), json!({})),
        call(&pool, "PUT", &merge, Some(&f.maintainer), json!({})),
    );
    let mut codes = [a.0.as_u16(), b.0.as_u16()];
    codes.sort_unstable();
    assert_eq!(codes, [200, 409], "{a:?} {b:?}");
    let parents = git(&f.root, &["rev-list", "--count", "main"]);
    assert_eq!(parents, "3", "exactly one merge commit");
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn conflicts_and_rebase(pool: PgPool) {
    let f = fixture(&pool, 99107).await;
    f.feature("feature");
    f.open(&pool, &f.developer, "feature", json!({})).await;
    // `main` changes the same line: a conflict.
    let main = commit(
        &f.root,
        &[&f.initial],
        &[
            ("app.txt", &APP.replace("l2\n", "two\n")),
            ("README.md", "# App\n"),
        ],
        "Main",
    );
    f.push(&pool, &f.maintainer, "main", &main).await;
    let check = ok(
        &pool,
        "GET",
        &format!("{}/mergeability", f.mr(1)),
        &f.developer,
        Value::Null,
    )
    .await;
    assert_eq!(check["detailed_merge_status"], "conflict", "{check}");
    assert_eq!(check["conflicts"], json!(["app.txt"]));
    assert_eq!(
        status(
            &pool,
            "PUT",
            &format!("{}/merge", f.mr(1)),
            Some(&f.developer),
            json!({})
        )
        .await,
        422
    );
    assert_eq!(
        status(
            &pool,
            "POST",
            &format!("{}/rebase", f.mr(1)),
            Some(&f.developer),
            Value::Null
        )
        .await,
        409
    );

    // Fast-forward only: a branch behind the target needs a rebase first.
    sqlx::query!("UPDATE projects SET merge_method='ff' WHERE id=$1", f.id)
        .execute(&pool)
        .await
        .unwrap();
    let side = commit(
        &f.root,
        &[&f.initial],
        &[
            ("app.txt", APP),
            ("README.md", "# App\n"),
            ("side.txt", "s\n"),
        ],
        "Side",
    );
    set_branch(&f.root, "side", &side);
    f.open(&pool, &f.developer, "side", json!({})).await;
    let check = ok(
        &pool,
        "GET",
        &format!("{}/mergeability", f.mr(2)),
        &f.developer,
        Value::Null,
    )
    .await;
    assert_eq!(check["detailed_merge_status"], "need_rebase", "{check}");
    let rebased = ok(
        &pool,
        "POST",
        &format!("{}/rebase", f.mr(2)),
        &f.developer,
        Value::Null,
    )
    .await;
    assert_eq!(rebased["rebased"], true);
    let new_head = rebased["sha"].as_str().unwrap().to_owned();
    assert_eq!(head(&f.root, "side").unwrap(), new_head);
    assert_eq!(git(&f.root, &["rev-parse", &format!("{new_head}^")]), main);
    let mr = ok(&pool, "GET", &f.mr(2), &f.developer, Value::Null).await;
    assert_eq!(mr["sha"], new_head, "the rebase recorded a new version");
    let again = ok(
        &pool,
        "POST",
        &format!("{}/rebase", f.mr(2)),
        &f.developer,
        Value::Null,
    )
    .await;
    assert_eq!(again["rebased"], false);
    ok(
        &pool,
        "PUT",
        &format!("{}/merge", f.mr(2)),
        &f.developer,
        json!({}),
    )
    .await;
    assert_eq!(head(&f.root, "main").unwrap(), new_head);
}

// ---------------------------------------------------------------------------------------
// Suggestions.

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn suggestions_single_batch_and_stale(pool: PgPool) {
    let f = fixture(&pool, 99108).await;
    let source = f.feature("feature");
    let mr = f.open(&pool, &f.developer, "feature", json!({})).await;
    let threads = format!("{}/discussions", f.mr(1));
    let suggest = |line: u32, text: &str| {
        json!({"body":format!("Try:\n\n```suggestion:-0+0\n{text}\n```\n"),
               "position":position(&mr, "app.txt", None, Some(line))})
    };
    // Line 2 is the added line; lines 3 and 4 are context lines of the new file.
    let one = ok(&pool, "POST", &threads, &f.reporter, suggest(2, "Two")).await;
    let note = one["notes"][0]["id"].as_i64().unwrap();
    let three = ok(
        &pool,
        "POST",
        &threads,
        &f.maintainer,
        json!({"body":"```suggestion:-0+0\nThree\n```","position":position(&mr, "app.txt", Some(3), Some(3))}),
    )
    .await;
    let four = ok(
        &pool,
        "POST",
        &threads,
        &f.maintainer,
        json!({"body":"```suggestion:-0+0\nFour\n```","position":position(&mr, "app.txt", Some(4), Some(4))}),
    )
    .await;
    let plain = ok(
        &pool,
        "POST",
        &threads,
        &f.reporter,
        json!({"body":"No suggestion here","position":position(&mr, "app.txt", None, Some(2))}),
    )
    .await;
    let apply = |n: i64| format!("{}/suggestions/{n}/apply", f.mr(1));
    assert_eq!(
        status(
            &pool,
            "POST",
            &apply(plain["notes"][0]["id"].as_i64().unwrap()),
            Some(&f.developer),
            json!({})
        )
        .await,
        400
    );
    let applied = ok(&pool, "POST", &apply(note), &f.developer, json!({})).await;
    let sha = applied["sha"].as_str().unwrap().to_owned();
    assert_eq!(head(&f.root, "feature").unwrap(), sha);
    assert_eq!(git(&f.root, &["rev-parse", &format!("{sha}^")]), source);
    assert!(git(&f.root, &["show", &format!("{sha}:app.txt")]).starts_with("l1\nTwo\nl3\n"));
    // The suggestion's author is the commit author, the applier its committer.
    let names = git(&f.root, &["log", "-1", "--format=%an|%cn", &sha]);
    let (author, committer) = names.split_once('|').unwrap();
    assert_ne!(author, committer);
    // Applying again: already applied.
    assert_eq!(
        status(&pool, "POST", &apply(note), Some(&f.developer), json!({})).await,
        409
    );
    let all = ok(&pool, "GET", &threads, &f.reporter, Value::Null).await;
    let first = all
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == one["id"])
        .unwrap();
    assert!(first["notes"][0]["suggestion_applied_at"].is_string());
    // Batch: both remaining suggestions in one commit, positions traced onto the new head.
    let ids = [&three, &four].map(|d| d["notes"][0]["id"].as_i64().unwrap());
    let batch = ok(
        &pool,
        "POST",
        &format!("{}/suggestions/batch_apply", f.mr(1)),
        &f.developer,
        json!({"note_ids":ids}),
    )
    .await;
    let sha = batch["sha"].as_str().unwrap().to_owned();
    assert!(
        git(&f.root, &["show", &format!("{sha}:app.txt")])
            .starts_with("l1\nTwo\nThree\nFour\nl5\n")
    );
    assert!(
        git(&f.root, &["log", "-1", "--format=%s", &sha])
            .contains("Apply 2 suggestion(s) to 1 file(s)")
    );

    // Stale: the source moved under a suggestion's line.
    let mr = ok(&pool, "GET", &f.mr(1), &f.developer, Value::Null).await;
    let five = ok(
        &pool,
        "POST",
        &threads,
        &f.maintainer,
        json!({"body":"```suggestion:-0+0\nFive\n```","position":position(&mr, "app.txt", Some(5), Some(5))}),
    )
    .await;
    let current = head(&f.root, "feature").unwrap();
    let changed =
        git(&f.root, &["show", &format!("{current}:app.txt")]).replace("l5\n", "l5 changed\n");
    let moved = commit(
        &f.root,
        &[&current],
        &[("app.txt", &changed), ("README.md", "# App\n")],
        "Change l5",
    );
    f.push(&pool, &f.developer, "feature", &moved).await;
    assert_eq!(
        status(
            &pool,
            "POST",
            &apply(five["notes"][0]["id"].as_i64().unwrap()),
            Some(&f.developer),
            json!({})
        )
        .await,
        409
    );
    assert_eq!(head(&f.root, "feature").unwrap(), moved);
}

// ---------------------------------------------------------------------------------------
// Closing issues and references.

async fn new_issue(pool: &PgPool, base: &str, s: &TestSession, input: Value) -> Value {
    ok(pool, "POST", &format!("{base}/issues"), s, input).await
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn closes_only_issues_the_merger_may_close(pool: PgPool) {
    let f = fixture(&pool, 99109).await;
    new_issue(&pool, &f.base, &f.developer, json!({"title":"Bug"})).await;
    new_issue(&pool, &f.base, &f.developer, json!({"title":"Other"})).await;
    // Another project the merger cannot see.
    let group = ns::create_group(&pool, f.owner.user_id, None, "Hidden".into(), "hidden")
        .await
        .unwrap();
    let hidden = ns::create_project(
        &pool,
        f.owner.user_id,
        group,
        "Secret".into(),
        "secret",
        "private".into(),
    )
    .await
    .unwrap();
    new_issue(
        &pool,
        &format!("/projects/{}", hidden.id),
        &f.owner,
        json!({"title":"Secret bug"}),
    )
    .await;
    // A project where the merger is only a Guest: the issue is visible but not closable.
    let shared = ns::create_project(
        &pool,
        f.owner.user_id,
        ns::group(&pool, f.owner.user_id, ns::Lookup::Path("hidden"))
            .await
            .unwrap()
            .unwrap(),
        "Shared".into(),
        "shared",
        "private".into(),
    )
    .await
    .unwrap();
    ns::add_member(
        &pool,
        f.owner.user_id,
        "project",
        shared.id,
        f.developer.user_id,
        10,
    )
    .await
    .unwrap()
    .unwrap();
    new_issue(
        &pool,
        &format!("/projects/{}", shared.id),
        &f.owner,
        json!({"title":"Shared bug"}),
    )
    .await;
    f.feature("feature");
    f.open(
        &pool,
        &f.developer,
        "feature",
        json!({"description":"Closes #1, hidden/secret#1 and hidden/shared#1"}),
    )
    .await;
    let closing = ok(
        &pool,
        "GET",
        &format!("{}/closes_issues", f.mr(1)),
        &f.developer,
        Value::Null,
    )
    .await;
    let iids: Vec<_> = closing
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["project_id"].as_i64().unwrap(),
                i["iid"].as_i64().unwrap(),
            )
        })
        .collect();
    assert!(iids.contains(&(f.id, 1)), "{closing}");
    assert!(
        !iids.iter().any(|(p, _)| *p == hidden.id),
        "hidden issues are never listed"
    );
    // Into a branch other than the default branch nothing closes.
    let base = head(&f.root, "main").unwrap();
    set_branch(&f.root, "release", &base);
    let side = commit(
        &f.root,
        &[&base],
        &[("app.txt", APP), ("README.md", "# App\n"), ("x.txt", "x\n")],
        "Fixes #2",
    );
    set_branch(&f.root, "side", &side);
    ok(
        &pool,
        "POST",
        &format!("{}/merge_requests", f.base),
        &f.developer,
        json!({"source_branch":"side","target_branch":"release","title":"Side"}),
    )
    .await;
    let closing = ok(
        &pool,
        "GET",
        &format!("{}/closes_issues", f.mr(2)),
        &f.developer,
        Value::Null,
    )
    .await;
    assert_eq!(closing[0]["iid"], 2, "commit messages count");
    ok(
        &pool,
        "PUT",
        &format!("{}/merge", f.mr(2)),
        &f.developer,
        json!({}),
    )
    .await;
    let other = ok(
        &pool,
        "GET",
        &format!("{}/issues/2", f.base),
        &f.developer,
        Value::Null,
    )
    .await;
    assert_eq!(other["state"], "opened");
    // Into the default branch: #1 closes, the hidden issue does not.
    ok(
        &pool,
        "PUT",
        &format!("{}/merge", f.mr(1)),
        &f.developer,
        json!({}),
    )
    .await;
    let bug = ok(
        &pool,
        "GET",
        &format!("{}/issues/1", f.base),
        &f.developer,
        Value::Null,
    )
    .await;
    assert_eq!(bug["state"], "closed");
    let notes = ok(
        &pool,
        "GET",
        &format!("{}/issues/1/discussions", f.base),
        &f.developer,
        Value::Null,
    )
    .await;
    assert!(notes.to_string().contains("!1"), "{notes}");
    let secret = sqlx::query_scalar!("SELECT state FROM issues WHERE project_id=$1", hidden.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(secret, "opened");
    // Guests cannot close issues (Reporter+ or the issue's author or assignee).
    let guest_only = sqlx::query_scalar!("SELECT state FROM issues WHERE project_id=$1", shared.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(guest_only, "opened");
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn references_never_link_hidden_items(pool: PgPool) {
    let f = fixture(&pool, 99110).await;
    let group = ns::create_group(&pool, f.owner.user_id, None, "Hidden".into(), "hidden")
        .await
        .unwrap();
    let hidden = ns::create_project(
        &pool,
        f.owner.user_id,
        group,
        "Secret".into(),
        "secret",
        "private".into(),
    )
    .await
    .unwrap();
    new_issue(
        &pool,
        &format!("/projects/{}", hidden.id),
        &f.owner,
        json!({"title":"Secret bug"}),
    )
    .await;
    new_issue(
        &pool,
        &f.base,
        &f.owner,
        json!({"title":"Private matter","confidential":true}),
    )
    .await;
    new_issue(&pool, &f.base, &f.owner, json!({"title":"Public bug"})).await;
    f.feature("feature");
    let body = "See #1, #2, hidden/secret#1, !1 and hidden/secret!1";
    f.open(&pool, &f.developer, "feature", json!({"description":body}))
        .await;
    // A reporter sees the MR and #2; the confidential issue (#1, not theirs) and the
    // hidden project's items stay plain text.
    let reporter_view = ok(&pool, "GET", &f.mr(1), &f.reporter, Value::Null).await;
    let html = reporter_view["description_html"].as_str().unwrap();
    assert!(html.contains("/team/app/-/issues/2"), "{html}");
    assert!(html.contains("/team/app/-/merge_requests/1"), "{html}");
    assert!(!html.contains("/hidden/secret"), "{html}");
    assert!(html.contains("hidden/secret#1"), "{html}");
    // The owner sees everything linked.
    let owner_view = ok(&pool, "GET", &f.mr(1), &f.owner, Value::Null).await;
    let html = owner_view["description_html"].as_str().unwrap();
    assert!(html.contains("/hidden/secret/-/issues/1"), "{html}");
    assert!(html.contains("/team/app/-/issues/1"), "{html}");
    // Cross-references: the visible issue lists the MR mention; the hidden one is untouched
    // for the reporter.
    let notes = ok(
        &pool,
        "GET",
        &format!("{}/issues/2/discussions", f.base),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert!(
        notes.to_string().contains("mentioned in merge request"),
        "{notes}"
    );
}

// ---------------------------------------------------------------------------------------
// Uploads.

async fn upload(
    pool: &PgPool,
    project: i64,
    session: Option<&TestSession>,
    name: &str,
    bytes: Vec<u8>,
) -> axum::response::Response {
    use axum::{Extension, body::Body, http::Request};
    use tower::ServiceExt;
    let mut builder = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/v1/projects/{project}/uploads?filename={name}"
        ))
        .header("origin", bigit_mail::origin())
        .header("content-type", "application/octet-stream");
    if let Some(s) = session {
        builder = builder
            .header("cookie", &s.cookie)
            .header("x-csrf-token", &s.csrf);
    }
    crate::routes::app()
        .layer(Extension(pool.clone()))
        .oneshot(builder.body(Body::from(bytes)).unwrap())
        .await
        .unwrap()
}

async fn fetch(
    pool: &PgPool,
    path: &str,
    session: Option<&TestSession>,
) -> axum::response::Response {
    use axum::{Extension, body::Body, http::Request};
    use tower::ServiceExt;
    let mut builder = Request::builder().method("GET").uri(path);
    if let Some(s) = session {
        builder = builder.header("cookie", &s.cookie);
    }
    crate::routes::app()
        .layer(Extension(pool.clone()))
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

const PNG: &[u8] =
    b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn uploads_are_sniffed_capped_and_private(pool: PgPool) {
    let f = fixture(&pool, 99111).await;
    for s in [None, Some(&f.outsider)] {
        assert_eq!(
            upload(&pool, f.id, s, "a.png", PNG.to_vec()).await.status(),
            404
        );
    }
    // An image (named .txt: the bytes decide) is shown inline.
    let response = upload(&pool, f.id, Some(&f.guest), "../../shot.txt", PNG.to_vec()).await;
    assert_eq!(response.status(), 200);
    let image: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 1 << 16).await.unwrap()).unwrap();
    let path = image["full_path"].as_str().unwrap().to_owned();
    assert!(path.starts_with(&format!("/-/uploads/{}/", f.id)), "{path}");
    assert!(!image["alt"].as_str().unwrap().contains('/'));
    assert!(image["markdown"].as_str().unwrap().starts_with("!["));
    let served = fetch(&pool, &path, Some(&f.guest)).await;
    assert_eq!(served.status(), 200);
    assert_eq!(served.headers()["content-type"], "image/png");
    assert_eq!(served.headers()["x-content-type-options"], "nosniff");
    assert!(
        !served.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    assert_eq!(
        to_bytes(served.into_body(), 1 << 16)
            .await
            .unwrap()
            .as_ref(),
        PNG
    );
    // HTML is never served inline.
    let response = upload(
        &pool,
        f.id,
        Some(&f.guest),
        "page.html",
        b"<html><script>alert(1)</script>".to_vec(),
    )
    .await;
    let html: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 1 << 16).await.unwrap()).unwrap();
    assert!(html["markdown"].as_str().unwrap().starts_with('['));
    let served = fetch(&pool, html["full_path"].as_str().unwrap(), Some(&f.guest)).await;
    assert!(
        served.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    assert_ne!(served.headers()["content-type"], "text/html");
    assert!(
        served.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("sandbox")
    );
    // Readers only: anonymous, outsiders and unknown or malformed secrets are 404.
    for s in [None, Some(&f.outsider)] {
        assert_eq!(fetch(&pool, &path, s).await.status(), 404);
    }
    let secret = path.split('/').nth(4).unwrap();
    for bad in [
        format!("/-/uploads/{}/{}/other.png", f.id, secret),
        format!("/-/uploads/{}/{}/x.png", f.id, "0".repeat(32)),
        format!("/-/uploads/{}/..%2F..%2Fetc/passwd", f.id),
        format!("/-/uploads/{}/{}%2F..%2F..%2Fx/x.png", f.id, &secret[..8]),
        format!("/-/uploads/{}/{}/x.png", f.id + 1, secret),
    ] {
        assert_eq!(
            fetch(&pool, &bad, Some(&f.owner)).await.status(),
            404,
            "{bad}"
        );
    }
    // Empty bodies and bodies over the cap are refused.
    assert_eq!(
        upload(&pool, f.id, Some(&f.guest), "e.txt", Vec::new())
            .await
            .status(),
        400
    );
    assert_eq!(
        upload(
            &pool,
            f.id,
            Some(&f.guest),
            "big.bin",
            vec![0u8; 10 * 1024 * 1024 + 1]
        )
        .await
        .status(),
        413
    );
    let rows = sqlx::query_scalar!(
        "SELECT count(*) AS \"n!\" FROM uploads WHERE project_id=$1",
        f.id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(rows, 2);
}

// ---------------------------------------------------------------------------------------
// Rate limiting.

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn write_limits_report_their_real_limit(pool: PgPool) {
    use bigit_db::identity::{Limit, throttle};
    let small = Limit {
        max: 2,
        window_seconds: 3600,
    };
    for remaining in [1, 0] {
        let w = throttle(&pool, "test|bucket", small).await.unwrap();
        assert!(w.allowed);
        assert_eq!(w.limit, 2);
        assert_eq!(w.remaining, remaining);
    }
    assert!(!throttle(&pool, "test|bucket", small).await.unwrap().allowed);
    // Security buckets keep 10 per 15 minutes.
    assert_eq!(Limit::STRICT.max, 10);
    assert_eq!(Limit::STRICT.window_seconds, 900);
    // A write endpoint reports its own bucket.
    let f = fixture(&pool, 99112).await;
    let response = request(
        &pool,
        "POST",
        &format!("{}/issues", f.base),
        Some(&f.guest),
        None,
        json!({"title":"x"}),
    )
    .await;
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["ratelimit-limit"], "300");
    assert_eq!(response.headers()["ratelimit-remaining"], "299");
    // Exhausted: 429 with Retry-After.
    sqlx::query!("UPDATE rate_limit_buckets SET tokens=1000")
        .execute(&pool)
        .await
        .unwrap();
    let response = request(
        &pool,
        "POST",
        &format!("{}/issues", f.base),
        Some(&f.guest),
        None,
        json!({"title":"y"}),
    )
    .await;
    assert_eq!(response.status(), 429);
    assert!(response.headers().contains_key("retry-after"));
}

// ---------------------------------------------------------------------------------------
// Editor support: preview, members, to-do count, reactions summaries and task toggles.

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn editor_endpoints(pool: PgPool) {
    let f = fixture(&pool, 99113).await;
    // Preview: any reader of the project (Guest+ for issues); references are viewer-aware.
    let preview = format!("{}/preview_markdown", f.base);
    new_issue(
        &pool,
        &f.base,
        &f.owner,
        json!({"title":"Secret","confidential":true}),
    )
    .await;
    for s in [None, Some(&f.outsider)] {
        assert_eq!(
            status(&pool, "POST", &preview, s, json!({"text":"x"})).await,
            404
        );
    }
    let html = ok(
        &pool,
        "POST",
        &preview,
        &f.guest,
        json!({"text":"**hi** #1"}),
    )
    .await;
    assert!(
        html["html"]
            .as_str()
            .unwrap()
            .contains("<strong>hi</strong>")
    );
    assert!(
        !html["html"].as_str().unwrap().contains("/-/issues/1"),
        "confidential stays unlinked for guests"
    );
    let html = ok(&pool, "POST", &preview, &f.reporter, json!({"text":"#1"})).await;
    assert!(
        html["html"]
            .as_str()
            .unwrap()
            .contains("/team/app/-/issues/1")
    );
    assert_eq!(
        status(
            &pool,
            "POST",
            &preview,
            Some(&f.guest),
            json!({"text":"x".repeat(102_401)})
        )
        .await,
        400
    );

    // Members including inherited group members, searchable and paged.
    let members = format!("{}/members/all", f.base);
    for s in [None, Some(&f.outsider)] {
        assert_eq!(status(&pool, "GET", &members, s, Value::Null).await, 404);
    }
    let all = ok(&pool, "GET", &members, &f.guest, Value::Null).await;
    assert_eq!(all.as_array().unwrap().len(), 5, "{all}");
    let owner = all
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == f.owner.user_id)
        .unwrap();
    assert_eq!(owner["access_level"], 50);
    assert!(
        all.as_array()
            .unwrap()
            .iter()
            .all(|m| m["id"] != f.outsider.user_id)
    );
    let page = ok(
        &pool,
        "GET",
        &format!("{members}?per_page=2"),
        &f.guest,
        Value::Null,
    )
    .await;
    assert_eq!(page.as_array().unwrap().len(), 2);
    let username = owner["username"].as_str().unwrap();
    let found = ok(
        &pool,
        "GET",
        &format!("{members}?search={}", &username[5..15]),
        &f.guest,
        Value::Null,
    )
    .await;
    assert_eq!(found.as_array().unwrap().len(), 1);

    // To-do count: signed-in users only, only targets they can still read.
    assert_eq!(
        status(&pool, "GET", "/todos/count", None, Value::Null).await,
        404
    );
    new_issue(
        &pool,
        &f.base,
        &f.owner,
        json!({"title":"For you","assignee_ids":[f.reporter.user_id]}),
    )
    .await;
    let count = ok(&pool, "GET", "/todos/count", &f.reporter, Value::Null).await;
    assert_eq!(count["pending"], 1);
    assert_eq!(
        ok(&pool, "GET", "/todos/count", &f.outsider, Value::Null).await["pending"],
        0
    );

    // Task toggles on an issue description: Reporter+ or the author; stale text is 409.
    let text = "- [ ] one\n- [ ] two\n";
    new_issue(
        &pool,
        &f.base,
        &f.guest,
        json!({"title":"Tasks","description":text}),
    )
    .await;
    let tasks = format!("{}/issues/3/tasks", f.base);
    let toggle =
        |expected: &str, index: usize| json!({"index":index,"checked":true,"expected":expected});
    for s in [None, Some(&f.outsider)] {
        assert_eq!(status(&pool, "PUT", &tasks, s, toggle(text, 1)).await, 404);
    }
    let other_guest = signed_in(&pool, false, false).await;
    ns::add_member(
        &pool,
        f.owner.user_id,
        "project",
        f.id,
        other_guest.user_id,
        10,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        status(&pool, "PUT", &tasks, Some(&other_guest), toggle(text, 1)).await,
        403
    );
    let issue = ok(&pool, "PUT", &tasks, &f.guest, toggle(text, 1)).await;
    assert_eq!(issue["description"], "- [ ] one\n- [x] two\n");
    assert_eq!(
        status(&pool, "PUT", &tasks, Some(&f.reporter), toggle(text, 0)).await,
        409
    );
    let current = issue["description"].as_str().unwrap();
    assert_eq!(
        status(&pool, "PUT", &tasks, Some(&f.reporter), toggle(current, 7)).await,
        422
    );
    ok(&pool, "PUT", &tasks, &f.reporter, toggle(current, 0)).await;

    // Notes: the author or Maintainer+.
    let thread = ok(
        &pool,
        "POST",
        &format!("{}/issues/3/discussions", f.base),
        &f.guest,
        json!({"body":text}),
    )
    .await;
    let note = thread["notes"][0]["id"].as_i64().unwrap();
    let note_tasks = format!("{}/issues/3/notes/{note}/tasks", f.base);
    assert_eq!(
        status(
            &pool,
            "PUT",
            &note_tasks,
            Some(&f.outsider),
            toggle(text, 0)
        )
        .await,
        404
    );
    assert_eq!(
        status(
            &pool,
            "PUT",
            &note_tasks,
            Some(&f.developer),
            toggle(text, 0)
        )
        .await,
        403
    );
    let toggled = ok(&pool, "PUT", &note_tasks, &f.guest, toggle(text, 0)).await;
    assert_eq!(toggled["body"], "- [x] one\n- [ ] two\n");
    assert_eq!(
        status(
            &pool,
            "PUT",
            &note_tasks,
            Some(&f.maintainer),
            toggle(text, 0)
        )
        .await,
        409
    );

    // Reactions are summarised on issues and notes without extra requests.
    ok(
        &pool,
        "POST",
        &format!("{}/issues/3/reactions", f.base),
        &f.reporter,
        json!({"name":"thumbsup"}),
    )
    .await;
    ok(
        &pool,
        "POST",
        &format!("{}/issues/3/notes/{note}/reactions", f.base),
        &f.reporter,
        json!({"name":"tada"}),
    )
    .await;
    ok(
        &pool,
        "POST",
        &format!("{}/issues/3/notes/{note}/reactions", f.base),
        &f.developer,
        json!({"name":"tada"}),
    )
    .await;
    let issue = ok(
        &pool,
        "GET",
        &format!("{}/issues/3", f.base),
        &f.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(
        issue["award_emoji"],
        json!([{"name":"thumbsup","count":1,"user_reacted":true}])
    );
    let threads = ok(
        &pool,
        "GET",
        &format!("{}/issues/3/discussions", f.base),
        &f.guest,
        Value::Null,
    )
    .await;
    let with_note = threads
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["notes"][0]["id"] == note)
        .unwrap();
    assert_eq!(
        with_note["notes"][0]["award_emoji"],
        json!([{"name":"tada","count":2,"user_reacted":false}])
    );

    // Merge request description and note tasks.
    f.feature("feature");
    f.open(&pool, &f.developer, "feature", json!({"description":text}))
        .await;
    let mr_tasks = format!("{}/tasks", f.mr(1));
    for s in [None, Some(&f.outsider), Some(&f.guest)] {
        assert_eq!(
            status(&pool, "PUT", &mr_tasks, s, toggle(text, 0)).await,
            404
        );
    }
    assert_eq!(
        status(&pool, "PUT", &mr_tasks, Some(&f.reporter), toggle(text, 0)).await,
        403
    );
    let mr = ok(&pool, "PUT", &mr_tasks, &f.maintainer, toggle(text, 0)).await;
    assert_eq!(mr["description"], "- [x] one\n- [ ] two\n");
    assert_eq!(
        status(&pool, "PUT", &mr_tasks, Some(&f.developer), toggle(text, 1)).await,
        409
    );
    let thread = ok(
        &pool,
        "POST",
        &format!("{}/discussions", f.mr(1)),
        &f.reporter,
        json!({"body":text}),
    )
    .await;
    let note = thread["notes"][0]["id"].as_i64().unwrap();
    let mr_note_tasks = format!("{}/notes/{note}/tasks", f.mr(1));
    assert_eq!(
        status(
            &pool,
            "PUT",
            &mr_note_tasks,
            Some(&f.guest),
            toggle(text, 0)
        )
        .await,
        404
    );
    assert_eq!(
        status(
            &pool,
            "PUT",
            &mr_note_tasks,
            Some(&f.developer),
            toggle(text, 0)
        )
        .await,
        403
    );
    let toggled = ok(&pool, "PUT", &mr_note_tasks, &f.reporter, toggle(text, 1)).await;
    assert_eq!(toggled["body"], "- [ ] one\n- [x] two\n");
    ok(
        &pool,
        "POST",
        &format!("{}/reactions", f.mr(1)),
        &f.reporter,
        json!({"name":"rocket"}),
    )
    .await;
    let mr = ok(&pool, "GET", &f.mr(1), &f.developer, Value::Null).await;
    assert_eq!(
        mr["award_emoji"],
        json!([{"name":"rocket","count":1,"user_reacted":false}])
    );
}

mod budgets;
mod followups;

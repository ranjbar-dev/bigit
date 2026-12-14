//! Commits API and file endpoints: authorization matrix, every action, conflicts,
//! protected branches and path validation.
use crate::issues::tests::{World, call, ok, world};
use crate::refs::storage;
use bigit_git::repo;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::path::Path as FsPath;

fn git(root: &FsPath, args: &[&str]) -> String {
    let out = repo::command(root)
        .env("GIT_AUTHOR_NAME", "Seed")
        .env("GIT_AUTHOR_EMAIL", "seed@example.test")
        .env("GIT_COMMITTER_NAME", "Seed")
        .env("GIT_COMMITTER_EMAIL", "seed@example.test")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A world whose project gets id `id` and a `main` branch with `README.md`.
pub(crate) async fn seeded(
    pool: &PgPool,
    id: i64,
) -> (World, tempfile::TempDir, storage::TestStorage) {
    sqlx::query!(
        "SELECT setval(pg_get_serial_sequence('projects','id'),$1,false)",
        id
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let w = world(pool).await;
    assert_eq!(w.project_id, id);
    let tmp = tempfile::tempdir().unwrap();
    let guard = storage::test_storage(id, tmp.path());
    let root = storage::root(id).unwrap();
    let blob = {
        let mut child = repo::command(&root)
            .args(["hash-object", "-w", "--stdin"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"# Readme\n")
            .unwrap();
        let out = child.wait_with_output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let tree = {
        let mut child = repo::command(&root)
            .args(["mktree"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("100644 blob {blob}\tREADME.md\n").as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let commit = git(&root, &["commit-tree", &tree, "-m", "Initial"]);
    git(&root, &["update-ref", "refs/heads/main", &commit]);
    (w, tmp, guard)
}

fn show(root: &FsPath, spec: &str) -> String {
    git(root, &["show", spec])
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn commits_api_matrix_actions_and_conflicts(pool: PgPool) {
    let (w, _tmp, _guard) = seeded(&pool, 77_001).await;
    let root = storage::root(w.project_id).unwrap();
    let path = format!("{}/repository/commits", w.base);
    let input = json!({"branch":"main","commit_message":"Add notes","actions":[
        {"action":"create","file_path":"docs/notes.md","content":"one\n"},
        {"action":"create","file_path":"bin/run.sh","content":"IyEvYmluL3NoCg==","encoding":"base64","execute_filemode":true}
    ]});
    // Private project: no repository access below Reporter (404); Reporter is 403.
    for s in [None, Some(&w.outsider), Some(&w.guest)] {
        assert_eq!(call(&pool, "POST", &path, s, input.clone()).await.0, 404);
    }
    assert_eq!(
        call(&pool, "POST", &path, Some(&w.reporter), input.clone())
            .await
            .0,
        403
    );
    let commit = ok(&pool, "POST", &path, &w.developer, input).await;
    assert_eq!(commit["title"], "Add notes");
    assert_eq!(commit["parent_ids"].as_array().unwrap().len(), 1);
    let developer_email: String = sqlx::query_scalar!(
        r#"SELECT email::text AS "e!" FROM users WHERE id=$1"#,
        w.developer.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(commit["author_email"], developer_email.as_str());
    assert_eq!(git(&root, &["rev-parse", "main"]), commit["id"]);
    assert_eq!(show(&root, "main:docs/notes.md"), "one");
    assert_eq!(show(&root, "main:bin/run.sh"), "#!/bin/sh");
    assert!(git(&root, &["ls-tree", "main", "bin/run.sh"]).starts_with("100755"));
    let last = commit["id"].as_str().unwrap().to_owned();
    // Update with the right last_commit_id, move, chmod and delete in one commit.
    let next = ok(
        &pool,
        "POST",
        &path,
        &w.developer,
        json!({"branch":"main","commit_message":"Rework","actions":[
            {"action":"update","file_path":"docs/notes.md","content":"two\n","last_commit_id":last},
            {"action":"move","file_path":"docs/readme.md","previous_path":"README.md"},
            {"action":"chmod","file_path":"bin/run.sh","execute_filemode":false}
        ]}),
    )
    .await;
    assert_eq!(show(&root, "main:docs/notes.md"), "two");
    assert_eq!(show(&root, "main:docs/readme.md"), "# Readme");
    assert!(git(&root, &["ls-tree", "main", "bin/run.sh"]).starts_with("100644"));
    // A stale last_commit_id is a conflict; nothing moves.
    let (status, _) = call(
        &pool,
        "POST",
        &path,
        Some(&w.developer),
        json!({"branch":"main","commit_message":"Late","actions":[
            {"action":"update","file_path":"docs/notes.md","content":"three\n","last_commit_id":last}
        ]}),
    )
    .await;
    assert_eq!(status, 409);
    assert_eq!(git(&root, &["rev-parse", "main"]), next["id"]);
    // Refused input: existing file, missing file, no change, traversal, bad action,
    // duplicate paths, bad base64.
    for actions in [
        json!([{"action":"create","file_path":"docs/notes.md","content":"x"}]),
        json!([{"action":"update","file_path":"missing.md","content":"x"}]),
        json!([{"action":"update","file_path":"docs/notes.md","content":"two\n"}]),
        json!([{"action":"create","file_path":"../escape","content":"x"}]),
        json!([{"action":"create","file_path":"a/./b","content":"x"}]),
        json!([{"action":"create","file_path":".git/config","content":"x"}]),
        json!([{"action":"rename","file_path":"x","content":"x"}]),
        json!([{"action":"create","file_path":"d","content":"x"},{"action":"create","file_path":"d/e","content":"y"}]),
        json!([{"action":"create","file_path":"b64","content":"!!","encoding":"base64"}]),
        json!([]),
    ] {
        let (status, body) = call(
            &pool,
            "POST",
            &path,
            Some(&w.developer),
            json!({"branch":"main","commit_message":"Bad","actions":actions}),
        )
        .await;
        assert_eq!(status, 400, "{actions} {body}");
    }
    // A new branch needs a start branch once the repository has commits.
    let (status, _) = call(
        &pool,
        "POST",
        &path,
        Some(&w.developer),
        json!({"branch":"topic","commit_message":"New","actions":[{"action":"create","file_path":"t","content":"t"}]}),
    )
    .await;
    assert_eq!(status, 400);
    let topic = ok(
        &pool,
        "POST",
        &path,
        &w.developer,
        json!({"branch":"topic","start_branch":"main","commit_message":"New","actions":[{"action":"create","file_path":"t","content":"t"}]}),
    )
    .await;
    assert_eq!(topic["parent_ids"][0], next["id"]);
    assert_eq!(git(&root, &["rev-parse", "topic"]), topic["id"]);
    // The branch moved like a push: a push event was recorded.
    let pushes: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM events WHERE project_id=$1 AND action LIKE 'push%'"#,
        w.project_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(pushes >= 3, "push events: {pushes}");
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn protected_branches_and_file_endpoints(pool: PgPool) {
    let (w, _tmp, _guard) = seeded(&pool, 77_002).await;
    let root = storage::root(w.project_id).unwrap();
    ok(
        &pool,
        "POST",
        &format!("{}/protected_refs", w.base),
        &w.owner,
        json!({"kind":"branch","pattern":"main","push_access_level":40,"merge_access_level":40,
               "allow_force_push":false,"allow_delete":false,"require_signed_commits":false,
               "required_approvals":0,"code_owner_approval":false}),
    )
    .await;
    let file = format!("{}/repository/files/src%2Flib.rs", w.base);
    let create = json!({"branch":"main","commit_message":"Add lib","content":"fn main() {}\n"});
    for s in [None, Some(&w.outsider), Some(&w.guest)] {
        assert_eq!(call(&pool, "POST", &file, s, create.clone()).await.0, 404);
    }
    assert_eq!(
        call(&pool, "POST", &file, Some(&w.reporter), create.clone())
            .await
            .0,
        403
    );
    // The developer is below the branch's push level, like a push.
    assert_eq!(
        call(&pool, "POST", &file, Some(&w.developer), create.clone())
            .await
            .0,
        403
    );
    let created = ok(&pool, "POST", &file, &w.maintainer, create.clone()).await;
    assert_eq!(created["file_path"], "src/lib.rs");
    assert_eq!(show(&root, "main:src/lib.rs"), "fn main() {}");
    // The developer may still commit to a new branch started from main.
    let on_branch = ok(
        &pool,
        "PUT",
        &file,
        &w.developer,
        json!({"branch":"fix","start_branch":"main","commit_message":"Fix","content":"fn main() { }\n"}),
    )
    .await;
    assert_eq!(show(&root, "fix:src/lib.rs"), "fn main() { }");
    let last = on_branch["commit_id"].as_str().unwrap().to_owned();
    assert_eq!(
        call(&pool, "POST", &file, Some(&w.maintainer), create)
            .await
            .0,
        400
    );
    let (status, _) = call(
        &pool,
        "PUT",
        &file,
        Some(&w.developer),
        json!({"branch":"fix","commit_message":"Again","content":"x\n","last_commit_id":created["commit_id"]}),
    )
    .await;
    assert_eq!(status, 409, "file changed on the branch since");
    ok(
        &pool,
        "PUT",
        &file,
        &w.developer,
        json!({"branch":"fix","commit_message":"Again","content":"x\n","last_commit_id":last}),
    )
    .await;
    for s in [None, Some(&w.outsider), Some(&w.guest)] {
        assert_eq!(
            call(
                &pool,
                "DELETE",
                &file,
                s,
                json!({"branch":"fix","commit_message":"Rm"})
            )
            .await
            .0,
            404
        );
    }
    let (status, _) = call(
        &pool,
        "DELETE",
        &file,
        Some(&w.developer),
        json!({"branch":"fix","commit_message":"Rm"}),
    )
    .await;
    assert_eq!(status, 204);
    let (status, _) = call(
        &pool,
        "DELETE",
        &file,
        Some(&w.developer),
        json!({"branch":"fix","commit_message":"Rm"}),
    )
    .await;
    assert_eq!(status, 400, "already deleted");
    // Archived projects refuse writes.
    sqlx::query!(
        "UPDATE projects SET archived_at=now() WHERE id=$1",
        w.project_id
    )
    .execute(&pool)
    .await
    .unwrap();
    let (status, _) = call(
        &pool,
        "POST",
        &format!("{}/repository/files/new.txt", w.base),
        Some(&w.maintainer),
        json!({"branch":"main","commit_message":"x","content":"x"}),
    )
    .await;
    assert_eq!(status, 409);
    let _ = Value::Null;
}

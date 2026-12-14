//! Wiki and snippet repositories over Git: who may fetch and push, real clones, and the
//! checks applied to pushed trees.
use super::super::tests::{credential, git_client, seed_main, setup};
use super::super::*;
use super::{post_receive, pre_receive};
use crate::identity::tests::signed_in;
use axum::{Extension, http::Request};
use bigit_db::{namespaces as ns, snippets};
use bigit_git::{
    merge::{Identity, RefUpdate},
    write::{self, Action, Base},
};
use bigit_server::repository::{HookInput, RefUpdate as HookUpdate};
use secrecy::ExposeSecret;
use std::path::Path;
use tokio::net::TcpListener;

/// Authorize one HTTP Git request: `Ok` or the rejection's status.
async fn authorize(
    pool: &PgPool,
    storage: &Storage,
    path: &str,
    service: &str,
    auth: &str,
) -> Status {
    let mut parts = Request::get(format!("/{path}.git/info/refs?service={service}"))
        .header(header::AUTHORIZATION, auth)
        .body(())
        .unwrap()
        .into_parts()
        .0;
    parts.extensions.insert(pool.clone());
    parts.extensions.insert(storage.clone());
    match Authorized::<Http>::from_request_parts(&mut parts, &()).await {
        Ok(_) => Status::OK,
        Err(r) => r.status(),
    }
}

/// `(fetch, push)` statuses for `path`.
async fn both(pool: &PgPool, storage: &Storage, path: &str, auth: &str) -> (u16, u16) {
    (
        authorize(pool, storage, path, "git-upload-pack", auth)
            .await
            .as_u16(),
        authorize(pool, storage, path, "git-receive-pack", auth)
            .await
            .as_u16(),
    )
}

async fn snippet(pool: &PgPool, project: Option<i64>, author: i64, visibility: &str) -> i64 {
    let mut conn = pool.acquire().await.unwrap();
    snippets::create(&mut conn, project, author, "s", "", visibility)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn wiki_and_snippet_repositories_follow_their_permissions(pool: PgPool) {
    let (group, owner) = setup(&pool).await;
    let project = db::project_id(&pool, "dev/team/demo")
        .await
        .unwrap()
        .unwrap();
    let user = signed_in(&pool, false, false).await.user_id;
    let auth = credential(&pool, user, "write_repository").await;
    let owner_auth = credential(&pool, owner, "write_repository").await;
    let temp = tempfile::tempdir().unwrap();
    let storage = Storage(temp.path().join("repos"));
    let wiki = "dev/team/demo.wiki";

    // Wiki: hidden without access, Guests fetch, Developers push.
    assert_eq!(both(&pool, &storage, wiki, &auth).await, (404, 404));
    ns::add_member(&pool, owner, "group", group.id, user, 10)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(both(&pool, &storage, wiki, &auth).await, (200, 403));
    ns::change_member(&pool, owner, "group", group.id, user, Some(30))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(both(&pool, &storage, wiki, &auth).await, (200, 200));
    // A read-only token cannot push anywhere.
    let read_only = credential(&pool, user, "read_repository").await;
    assert_eq!(both(&pool, &storage, wiki, &read_only).await.1, 401);
    // Project, deploy and job tokens open project repositories only.
    let project_token = format!("bgp_{}", bigit_crypto::token().unwrap().expose_secret());
    let header = format!("Basic {}", STANDARD.encode(format!("x:{project_token}")));
    assert_eq!(both(&pool, &storage, wiki, &header).await, (401, 401));
    sqlx::query!("UPDATE projects SET archived_at=now() WHERE id=$1", project)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(both(&pool, &storage, wiki, &auth).await, (200, 403));
    sqlx::query!(
        "UPDATE projects SET archived_at=NULL,wiki_enabled=false WHERE id=$1",
        project
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(both(&pool, &storage, wiki, &owner_auth).await, (404, 404));
    sqlx::query!("UPDATE projects SET wiki_enabled=true WHERE id=$1", project)
        .execute(&pool)
        .await
        .unwrap();

    // Personal snippets: private ones are the author's; internal ones are readable by
    // every user and pushed by the author only.
    let private = snippet(&pool, None, owner, "private").await;
    let path = format!("snippets/{private}");
    assert_eq!(both(&pool, &storage, &path, &auth).await, (404, 404));
    assert_eq!(both(&pool, &storage, &path, &owner_auth).await, (200, 200));
    let internal = snippet(&pool, None, owner, "internal").await;
    let path = format!("snippets/{internal}");
    assert_eq!(both(&pool, &storage, &path, &auth).await, (200, 403));
    // A snippet is only reachable at its own path.
    assert_eq!(
        both(
            &pool,
            &storage,
            &format!("dev/team/demo/snippets/{internal}"),
            &owner_auth
        )
        .await,
        (404, 404)
    );
    // Project snippets: the author or a Maintainer+ pushes; other members fetch.
    let theirs = snippet(&pool, Some(project), owner, "private").await;
    let path = format!("dev/team/demo/snippets/{theirs}");
    assert_eq!(both(&pool, &storage, &path, &auth).await, (200, 403));
    assert_eq!(
        both(&pool, &storage, &format!("snippets/{theirs}"), &owner_auth).await,
        (404, 404)
    );
    ns::change_member(&pool, owner, "group", group.id, user, Some(40))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(both(&pool, &storage, &path, &auth).await, (200, 200));
    let stranger = signed_in(&pool, false, false).await.user_id;
    let stranger_auth = credential(&pool, stranger, "write_repository").await;
    assert_eq!(
        both(&pool, &storage, &path, &stranger_auth).await,
        (404, 404)
    );
    assert_eq!(
        both(&pool, &storage, "snippets/999999", &owner_auth).await,
        (404, 404)
    );

    // Real clones of a wiki and a snippet over HTTP.
    seed_main(&bigit_git::repo::ensure_kind_at(&storage.0, Repo::Wiki, project).unwrap()).await;
    seed_main(&bigit_git::repo::ensure_kind_at(&storage.0, Repo::Snippet, internal).unwrap()).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = register_at(Router::new(), storage.clone()).layer(Extension(pool.clone()));
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let dir = temp.path();
    let wiki_url = format!("http://{addr}/dev/team/demo.wiki.git");
    let snippet_url = format!("http://{addr}/snippets/{internal}.git");
    assert!(git_client(dir, &["clone", &wiki_url, "wiki"], Some(&auth)).await);
    assert!(git_client(dir, &["clone", &snippet_url, "snippet"], Some(&auth)).await);
    assert!(!git_client(dir, &["clone", &wiki_url, "denied"], Some(&stranger_auth)).await);
    assert!(!dir.join("denied").exists());
}

fn identity() -> Identity {
    Identity::now("Test", "test@example.test")
}

/// Write a commit into `root` without moving any ref, as a push would before its hooks.
fn pushed(root: &Path, base: Base, actions: &[Action]) -> RefUpdate {
    write::commit(
        root,
        "main",
        &base,
        actions,
        "push",
        &identity(),
        &identity(),
    )
    .unwrap()
}

fn create(path: &str, content: &str) -> Action {
    Action::Create {
        path: path.into(),
        content: content.as_bytes().to_vec(),
        executable: false,
    }
}

fn input(user: i64, id: i64, update: &RefUpdate) -> HookInput {
    HookInput {
        project_id: id,
        user_id: user,
        updates: vec![HookUpdate {
            ref_name: update.ref_name.clone(),
            old_sha: update.old_sha.clone(),
            new_sha: update.new_sha.clone(),
        }],
        push_options: Vec::new(),
    }
}

fn move_main(root: &Path, update: &RefUpdate) {
    let status = bigit_git::repo::command(root)
        .args(["update-ref", "refs/heads/main", &update.new_sha])
        .status()
        .unwrap();
    assert!(status.success());
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn pushes_to_wikis_and_snippets_are_checked(pool: PgPool) {
    let (group, owner) = setup(&pool).await;
    let project = db::project_id(&pool, "dev/team/demo")
        .await
        .unwrap()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let wiki = bigit_git::repo::ensure_kind_at(temp.path(), Repo::Wiki, project).unwrap();
    let secret = "0123456789abcdef0123456789abcdef";
    let first = pushed(
        &wiki,
        Base::NewBranch { start: None },
        &[
            create("home.md", "# Home"),
            create(&format!("uploads/{secret}/a.png"), "png"),
        ],
    );
    let allowed = pre_receive(
        &pool,
        Repo::Wiki,
        wiki.clone(),
        &input(owner, project, &first),
        None,
    )
    .await;
    assert!(allowed.allowed, "{}", allowed.message);
    // A Guest may not push.
    let guest = signed_in(&pool, false, false).await.user_id;
    ns::add_member(&pool, owner, "group", group.id, guest, 10)
        .await
        .unwrap()
        .unwrap();
    assert!(
        !pre_receive(
            &pool,
            Repo::Wiki,
            wiki.clone(),
            &input(guest, project, &first),
            None
        )
        .await
        .allowed
    );
    // Pages and attachments only.
    for bad in ["script.sh", "uploads/x.md", ".gitattributes"] {
        let update = pushed(&wiki, Base::NewBranch { start: None }, &[create(bad, "x")]);
        let result = pre_receive(
            &pool,
            Repo::Wiki,
            wiki.clone(),
            &input(owner, project, &update),
            None,
        )
        .await;
        assert!(!result.allowed, "{bad}");
    }
    // Only main, never deleted, never rewritten.
    let mut other = first.clone();
    other.ref_name = "refs/heads/other".into();
    assert!(
        !pre_receive(
            &pool,
            Repo::Wiki,
            wiki.clone(),
            &input(owner, project, &other),
            None
        )
        .await
        .allowed
    );
    move_main(&wiki, &first);
    let deletion = RefUpdate {
        ref_name: "refs/heads/main".into(),
        old_sha: first.new_sha.clone(),
        new_sha: bigit_core::refs::ZERO.into(),
    };
    assert!(
        !pre_receive(
            &pool,
            Repo::Wiki,
            wiki.clone(),
            &input(owner, project, &deletion),
            None
        )
        .await
        .allowed
    );
    let unrelated = write::commit(
        &wiki,
        "unrelated",
        &Base::NewBranch { start: None },
        &[create("home.md", "other")],
        "push",
        &identity(),
        &identity(),
    )
    .unwrap();
    let rewrite = RefUpdate {
        ref_name: "refs/heads/main".into(),
        old_sha: first.new_sha.clone(),
        new_sha: unrelated.new_sha,
    };
    assert!(
        !pre_receive(
            &pool,
            Repo::Wiki,
            wiki.clone(),
            &input(owner, project, &rewrite),
            None
        )
        .await
        .allowed
    );
    let next = pushed(
        &wiki,
        Base::Branch {
            head: first.new_sha.clone(),
        },
        &[create("guide/setup.md", "Setup")],
    );
    assert!(
        pre_receive(
            &pool,
            Repo::Wiki,
            wiki.clone(),
            &input(owner, project, &next),
            None
        )
        .await
        .allowed
    );

    // Snippets: flat, one to ten files; a push refreshes the recorded files.
    let id = snippet(&pool, None, owner, "private").await;
    let root = bigit_git::repo::ensure_kind_at(temp.path(), Repo::Snippet, id).unwrap();
    let nested = pushed(
        &root,
        Base::NewBranch { start: None },
        &[create("dir/a.txt", "x")],
    );
    assert!(
        !pre_receive(
            &pool,
            Repo::Snippet,
            root.clone(),
            &input(owner, id, &nested),
            None
        )
        .await
        .allowed
    );
    let many: Vec<Action> = (0..11).map(|i| create(&format!("f{i}.txt"), "x")).collect();
    let many = pushed(&root, Base::NewBranch { start: None }, &many);
    assert!(
        !pre_receive(
            &pool,
            Repo::Snippet,
            root.clone(),
            &input(owner, id, &many),
            None
        )
        .await
        .allowed
    );
    let good = pushed(
        &root,
        Base::NewBranch { start: None },
        &[create("a.txt", "a"), create("b.rs", "fn main() {}")],
    );
    let stranger = signed_in(&pool, false, false).await.user_id;
    assert!(
        !pre_receive(
            &pool,
            Repo::Snippet,
            root.clone(),
            &input(stranger, id, &good),
            None
        )
        .await
        .allowed
    );
    let result = pre_receive(
        &pool,
        Repo::Snippet,
        root.clone(),
        &input(owner, id, &good),
        None,
    )
    .await;
    assert!(result.allowed, "{}", result.message);
    move_main(&root, &good);
    assert!(
        post_receive(&pool, Repo::Snippet, root.clone(), &input(owner, id, &good))
            .await
            .allowed
    );
    let row = sqlx::query!("SELECT head_sha,file_paths FROM snippets WHERE id=$1", id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.head_sha.as_deref(), Some(good.new_sha.as_str()));
    assert_eq!(row.file_paths, ["a.txt", "b.rs"]);
}

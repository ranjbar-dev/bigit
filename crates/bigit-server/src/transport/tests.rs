use super::*;
use crate::identity::tests::signed_in;
use axum::{Extension, http::Request};
use bigit_db::{namespaces as ns, repository_tokens as scoped, tokens};
use secrecy::ExposeSecret;
use std::path::Path;
use tokio::net::TcpListener;
use tower::ServiceExt;

pub(super) async fn credential(pool: &PgPool, user: i64, scope: &str) -> String {
    let token = format!("bgt_{}", bigit_crypto::token().unwrap().expose_secret());
    let expires = time::OffsetDateTime::now_utc().unix_timestamp() + 3600;
    tokens::issue(
        pool,
        user,
        scope,
        &[scope.into()],
        expires,
        &token[..8],
        &bigit_crypto::digest(&token),
    )
    .await
    .unwrap()
    .unwrap();
    format!("Basic {}", STANDARD.encode(format!("oauth2:{token}")))
}

pub(super) async fn setup(pool: &PgPool) -> (ns::Group, i64) {
    let owner = signed_in(pool, false, false).await.user_id;
    let group = ns::create_group(pool, owner, None, "Development".into(), "dev")
        .await
        .unwrap();
    let sub = ns::create_group(pool, owner, Some(group), "Team".into(), "team")
        .await
        .unwrap();
    ns::create_project(pool, owner, sub, "Demo".into(), "demo", "private".into())
        .await
        .unwrap();
    (
        ns::group(pool, owner, ns::Lookup::Path("dev"))
            .await
            .unwrap()
            .unwrap(),
        owner,
    )
}

#[test]
fn exact_routes_only() {
    for uri in [
        "/org/proj.git/info/refs?service=git-upload-pack&service=git-receive-pack",
        "/org/proj.git/info/refs?service=git-shell",
        "/org/../proj.git/info/refs?service=git-upload-pack",
        "/org/%2fproj.git/info/refs?service=git-upload-pack",
        "/org/proj.git/git-upload-pack",
        "/org/proj.git/HEAD",
    ] {
        let (parts, _) = Request::get(uri).body(()).unwrap().into_parts();
        assert!(route(&parts).is_none());
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn authenticate_every_discovery_and_rpc(pool: PgPool) {
    let (group, owner) = setup(&pool).await;
    let user = signed_in(&pool, false, false).await.user_id;
    let auth = credential(&pool, user, "write_repository").await;
    let root = tempfile::tempdir().unwrap();
    let storage = Storage(root.path().to_owned());
    let router = register_at(Router::new(), storage.clone()).layer(Extension(pool.clone()));
    for level in [0, 20, 30] {
        if level > 0 {
            if level == 20 {
                ns::add_member(&pool, owner, "group", group.id, user, level)
                    .await
                    .unwrap()
                    .unwrap();
            } else {
                ns::change_member(&pool, owner, "group", group.id, user, Some(level))
                    .await
                    .unwrap()
                    .unwrap();
            }
        }
        for name in ["git-upload-pack", "git-receive-pack"] {
            for advertise in [true, false] {
                let req = || {
                    if advertise {
                        Request::get(format!("/dev/team/demo.git/info/refs?service={name}"))
                    } else {
                        Request::post(format!("/dev/team/demo.git/{name}")).header(
                            header::CONTENT_TYPE,
                            format!("application/x-{name}-request"),
                        )
                    }
                };
                let r = router
                    .clone()
                    .oneshot(req().body(Body::empty()).unwrap())
                    .await
                    .unwrap();
                assert_eq!(r.status(), Status::UNAUTHORIZED);
                assert!(r.headers().contains_key(header::WWW_AUTHENTICATE));
                let mut parts = req()
                    .header(header::AUTHORIZATION, &auth)
                    .body(())
                    .unwrap()
                    .into_parts()
                    .0;
                parts.extensions.insert(pool.clone());
                parts.extensions.insert(storage.clone());
                let authorized = Authorized::<Http>::from_request_parts(&mut parts, &()).await;
                let needed = if name == "git-receive-pack" { 30 } else { 20 };
                if level < needed {
                    assert_eq!(authorized.err().unwrap().status(), HIDDEN);
                } else {
                    assert!(authorized.is_ok());
                }
            }
        }
    }
}

pub(super) async fn generate(dir: &Path, name: &str) -> russh::keys::PrivateKey {
    let path = dir.join(name);
    assert!(
        Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&path)
            .status()
            .await
            .unwrap()
            .success()
    );
    russh::keys::PrivateKey::read_openssh_file(&path).unwrap()
}

/// Opens a session without a command, as `ssh` (`-T` or `-tt`) does.
async fn greeting(dir: &Path, addr: std::net::SocketAddr, tty: &str) -> std::process::Output {
    Command::new("ssh")
        .args([tty, "-F", "none", "-i", "client"])
        .args(["-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes"])
        .args(["-o", "StrictHostKeyChecking=yes"])
        .args(["-o", "UserKnownHostsFile=known_hosts"])
        .args(["-p", &addr.port().to_string(), "git@127.0.0.1"])
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap()
}

async fn clone_git(dir: &Path, url: &str, dest: &str, auth: Option<&str>) -> bool {
    git_client(dir, &["clone", url, dest], auth).await
}

pub(super) async fn git_client(dir: &Path, args: &[&str], auth: Option<&str>) -> bool {
    let mut client = Command::from(bigit_git::repo::command(dir));
    client.env("GIT_ALLOW_PROTOCOL","http:ssh")
        .env("GIT_SSH_COMMAND","ssh -F none -i client -o BatchMode=yes -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile=known_hosts")
        .current_dir(dir);
    if let Some(value) = auth {
        client
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "http.extraHeader")
            .env("GIT_CONFIG_VALUE_0", format!("Authorization: {value}"));
    }
    let result = tokio::time::timeout(
        Duration::from_secs(30),
        client.kill_on_drop(true).args(args).output(),
    )
    .await
    .unwrap()
    .unwrap();
    result.status.success()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn real_git_http_and_ssh_clone(pool: PgPool) {
    let (group, owner) = setup(&pool).await;
    let user = signed_in(&pool, false, false).await.user_id;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let storage = Storage(root.join("repos"));
    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_url = format!("http://{}/dev/team/demo.git", http.local_addr().unwrap());
    let router = register_at(Router::new(), storage.clone()).layer(Extension(pool.clone()));
    tokio::spawn(async move { axum::serve(http, router).await.unwrap() });
    let host = generate(root, "host").await;
    let key = generate(root, "client").await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    std::fs::write(
        root.join("known_hosts"),
        format!(
            "[127.0.0.1]:{} {}\n",
            addr.port(),
            host.public_key().to_openssh().unwrap()
        ),
    )
    .unwrap();
    let url = format!("ssh://git@{addr}/dev/team/demo.git");
    ssh::serve(pool.clone(), host, listener, storage.clone());
    let auth = credential(&pool, user, "read_repository").await;
    assert!(!clone_git(root, &http_url, "denied-http", Some(&auth)).await);
    assert!(!clone_git(root, &url, "unregistered", None).await);
    let refused = greeting(root, addr, "-T").await;
    assert!(!refused.status.success() && refused.stdout.is_empty());
    let parsed =
        bigit_git::parse_ssh("integration", &key.public_key().to_openssh().unwrap(), None).unwrap();
    bigit_db::keys::add_ssh(
        &pool,
        user,
        &parsed.title,
        &parsed.key_type,
        &parsed.public_key,
        &parsed.fingerprint,
        None,
    )
    .await
    .unwrap()
    .unwrap();
    let name = bigit_db::registry::active_user(&pool, user)
        .await
        .unwrap()
        .unwrap();
    let output = greeting(root, addr, "-T").await;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("Welcome to BiGit, @{name}!\n")
    );
    // A forced terminal is refused, not left waiting for a reply.
    let output = greeting(root, addr, "-tt").await;
    assert!(String::from_utf8_lossy(&output.stderr).contains("PTY allocation request failed"));
    assert!(!clone_git(root, &url, "denied-ssh", None).await);
    ns::add_member(&pool, owner, "group", group.id, user, 20)
        .await
        .unwrap()
        .unwrap();
    let id = db::project_id(&pool, "dev/team/demo")
        .await
        .unwrap()
        .unwrap();
    let repo = bigit_git::repo::ensure_at(&storage.0, id).unwrap();
    seed_main(&repo).await;
    assert!(clone_git(root, &http_url, "http", Some(&auth)).await);
    assert!(clone_git(root, &url, "ssh", None).await);
    for dest in ["http", "ssh"] {
        let state = Command::from(bigit_git::repo::command(&root.join(dest)))
            .args(["log", "-1", "--format=%s"])
            .output()
            .await
            .unwrap();
        assert!(state.status.success());
        assert_eq!(String::from_utf8(state.stdout).unwrap().trim(), "initial");
    }
}

pub(super) async fn seed_main(repo: &Path) {
    // Seed a bare repository without touching another checkout or enabling file transport.
    async fn seed(repo: &Path, args: &[&str]) -> String {
        let result = Command::from(bigit_git::repo::command(repo))
            .args([
                "-c",
                "user.name=Integration",
                "-c",
                "user.email=test@example.test",
            ])
            .args(args)
            .output()
            .await
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    }
    let tree = seed(repo, &["hash-object", "-t", "tree", "-w", "--stdin"]).await;
    let commit = seed(repo, &["commit-tree", &tree, "-m", "initial"]).await;
    seed(repo, &["update-ref", "refs/heads/main", &commit]).await;
}

struct GitHttp {
    project: i64,
    owner: i64,
    temp: tempfile::TempDir,
    url: String,
    sibling: String,
    status: std::sync::Arc<std::sync::atomic::AtomicU16>,
}

impl GitHttp {
    async fn start(pool: &PgPool) -> Self {
        let (group, owner) = setup(pool).await;
        // An internal sibling is readable even by a bot with no membership.
        // Only the token's own destination check should deny this request.
        let other = ns::create_project(
            pool,
            owner,
            group,
            "Other".into(),
            "other",
            "internal".into(),
        )
        .await
        .unwrap();
        let project = db::project_id(pool, "dev/team/demo")
            .await
            .unwrap()
            .unwrap();
        let temp = tempfile::tempdir().unwrap();
        let storage = Storage(temp.path().join("repos"));
        let repo = bigit_git::repo::ensure_at(&storage.0, project).unwrap();
        seed_main(&repo).await;
        seed_main(&bigit_git::repo::ensure_at(&storage.0, other.id).unwrap()).await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let status = std::sync::Arc::new(std::sync::atomic::AtomicU16::new(0));
        let capture = status.clone();
        let router = register_at(Router::new(), storage)
            .layer(Extension(pool.clone()))
            .layer(axum::middleware::map_response(move |response: Response| {
                capture.store(
                    response.status().as_u16(),
                    std::sync::atomic::Ordering::SeqCst,
                );
                async move { response }
            }));
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            project,
            owner,
            temp,
            status,
            url: format!("http://{addr}/dev/team/demo.git"),
            sibling: format!("http://{addr}/dev/other.git"),
        }
    }

    async fn check(&self, auth: &str, args: &[&str], expected: Status) {
        use std::sync::atomic::Ordering;
        self.status.store(0, Ordering::SeqCst);
        let checkout = self.temp.path().join("checkout");
        let dir = if args.first() == Some(&"push") {
            checkout.as_path()
        } else {
            self.temp.path()
        };
        let success = git_client(dir, args, Some(auth)).await;
        // A denial must come from the server, never a client setup error or a rate limit.
        assert_eq!(
            self.status.load(Ordering::SeqCst),
            expected.as_u16(),
            "{args:?}"
        );
        assert_eq!(success, expected.is_success(), "{args:?}");
    }
    async fn read(&self, auth: &str, expected: Status) {
        self.check(
            auth,
            &["ls-remote", "--exit-code", &self.url, "refs/heads/main"],
            expected,
        )
        .await;
    }
    async fn check_read_only(&self, auth: &str) {
        self.check(auth, &["clone", &self.url, "checkout"], Status::OK)
            .await;
        self.check(
            auth,
            &["ls-remote", "--exit-code", &self.sibling, "refs/heads/main"],
            Status::UNAUTHORIZED,
        )
        .await;
        self.check_write(auth, false).await;
    }
    async fn check_write(&self, auth: &str, write: bool) {
        // Dry-run negotiates receive-pack using the real Git client without mutating refs.
        self.check(
            auth,
            &["push", "--dry-run", &self.url, "HEAD:refs/heads/topic"],
            if write {
                Status::OK
            } else {
                Status::UNAUTHORIZED
            },
        )
        .await;
    }
}

fn basic_header(login: &str, token: &SecretString) -> String {
    format!(
        "Basic {}",
        STANDARD.encode(format!("{login}:{}", token.expose_secret()))
    )
}

async fn expire(pool: &PgPool, id: i64) {
    let result=sqlx::query!("UPDATE repository_tokens SET created_at=now()-interval '1 day',expires_at=now()-interval '1 minute' WHERE id=$1",id).execute(pool).await.unwrap();
    assert_eq!(result.rows_affected(), 1);
}

async fn deploy(pool: &PgPool, server: &GitHttp, scopes: &[&str]) -> (i64, String) {
    let token = crate::tokens::issue_secret("bgd_").unwrap();
    let raw = token.expose_secret();
    let entry = scoped::issue(
        pool,
        server.project,
        server.owner,
        scoped::Credential {
            kind: "deploy",
            name: "deployment",
            prefix: &raw[..8],
            hash: &bigit_crypto::digest(raw),
            scopes: &scopes.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            expiry: time::OffsetDateTime::now_utc().unix_timestamp() + 3600,
        },
    )
    .await
    .unwrap()
    .unwrap();
    (entry.id, basic_header("deployment", &token))
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn real_git_deploy_scope_revocation_and_expiry(pool: PgPool) {
    let server = GitHttp::start(&pool).await;
    let (id, read) = deploy(&pool, &server, &["read_repository"]).await;
    server.check_read_only(&read).await;
    assert!(
        scoped::revoke(&pool, server.project, server.owner, "deploy", id)
            .await
            .unwrap()
    );
    server.read(&read, Status::UNAUTHORIZED).await;
    let (_, registry) = deploy(&pool, &server, &["read_registry"]).await;
    server.read(&registry, Status::UNAUTHORIZED).await;
    let (id, write) = deploy(&pool, &server, &["read_repository", "write_repository"]).await;
    server.read(&write, Status::OK).await;
    server.check_write(&write, true).await;
    expire(&pool, id).await;
    server.read(&write, Status::UNAUTHORIZED).await;
    server.check_write(&write, false).await;
}

/// A running CI job (pipeline `iid`) with a job token for `scope`.
async fn job(pool: &PgPool, server: &GitHttp, iid: i64, scope: &str) -> (i64, SecretString) {
    let token = crate::tokens::issue_secret("bgj_").unwrap();
    let raw = token.expose_secret();
    // Seed the same hashed credential the CI service issues, with a real owner as the
    // job actor and a real (running) job behind it.
    let pipeline = sqlx::query_scalar!(
        "INSERT INTO ci_pipelines(project_id,iid,ref,sha,source,status,info,user_id)
        VALUES($1,$2,'main',repeat('a',40),'push','running','{}',$3) RETURNING id",
        server.project,
        iid,
        server.owner
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let stage = sqlx::query_scalar!("INSERT INTO ci_stages(pipeline_id,name,position,status) VALUES($1,'test',0,'running') RETURNING id",
        pipeline).fetch_one(pool).await.unwrap();
    let job_id = sqlx::query_scalar!("INSERT INTO ci_jobs(pipeline_id,project_id,stage_id,stage_position,name,status,when_,spec,user_id)
        VALUES($1,$2,$3,0,'build','running','on_success','{}',$4) RETURNING id",
        pipeline, server.project, stage, server.owner).fetch_one(pool).await.unwrap();
    let id=sqlx::query_scalar!("INSERT INTO repository_tokens(project_id,user_id,kind,name,token_hash,token_prefix,scopes,job_id,expires_at)
        VALUES($1,$2,'job','build',$3,$4,ARRAY[$5::text],$6,now()+interval '1 hour') RETURNING id",
        server.project,server.owner,&bigit_crypto::digest(raw)[..],&raw[..8],scope,job_id)
        .fetch_one(pool).await.unwrap();
    (id, token)
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn real_git_job_scope_revocation_and_expiry(pool: PgPool) {
    let server = GitHttp::start(&pool).await;
    let (id, token) = job(&pool, &server, 1, "read_repository").await;
    let auth = basic_header("gitlab-ci-token", &token);
    server.check_read_only(&auth).await;
    server
        .read(&basic_header("deployment", &token), Status::UNAUTHORIZED)
        .await;
    sqlx::query!(
        "UPDATE repository_tokens SET revoked_at=now() WHERE id=$1 AND kind='job'",
        id
    )
    .execute(&pool)
    .await
    .unwrap();
    server.read(&auth, Status::UNAUTHORIZED).await;
    let (_, registry) = job(&pool, &server, 2, "read_registry").await;
    server
        .read(
            &basic_header("gitlab-ci-token", &registry),
            Status::UNAUTHORIZED,
        )
        .await;
    let (id, token) = job(&pool, &server, 3, "read_repository").await;
    let auth = basic_header("gitlab-ci-token", &token);
    server.read(&auth, Status::OK).await;
    expire(&pool, id).await;
    server.read(&auth, Status::UNAUTHORIZED).await;
    // A pipeline started by an administrator clones too (SECURITY.md: the job token
    // carries the triggering user's access, capped; it is still read-only).
    sqlx::query!("UPDATE users SET is_admin=true WHERE id=$1", server.owner)
        .execute(&pool)
        .await
        .unwrap();
    let (_, token) = job(&pool, &server, 4, "read_repository").await;
    let auth = basic_header("gitlab-ci-token", &token);
    server.read(&auth, Status::OK).await;
    server.check_write(&auth, false).await;
}

fn git_service(args: &[&str]) -> Pack {
    let child = Command::new("git")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    Pack {
        child,
        _slot: SLOTS.try_acquire().unwrap(),
        #[cfg(unix)]
        _hooks: None,
    }
}

#[tokio::test]
async fn exchange_outcome_follows_the_git_exit_status() {
    // An SSH client can keep its input open, and keep writing, after Git has
    // answered and exited. That must not turn a successful push into a failure.
    let mut out = Vec::new();
    git_service(&["version"])
        .exchange(tokio::io::repeat(b'0'), &mut out)
        .await
        .unwrap();
    assert!(out.starts_with(b"git version"));
    let mut out = Vec::new();
    assert!(
        git_service(&["no-such-service"])
            .exchange(tokio::io::empty(), &mut out)
            .await
            .is_err()
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn real_git_deploy_key_clone_is_project_bound(pool: PgPool) {
    let (group, owner) = setup(&pool).await;
    let sub = ns::group(&pool, owner, ns::Lookup::Path("dev/team"))
        .await
        .unwrap()
        .unwrap();
    ns::create_project(&pool, owner, sub, "Other".into(), "other", "private".into())
        .await
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let storage = Storage(root.join("repos"));
    let host = generate(root, "host").await;
    let key = generate(root, "client").await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    std::fs::write(
        root.join("known_hosts"),
        format!(
            "[127.0.0.1]:{} {}\n",
            addr.port(),
            host.public_key().to_openssh().unwrap()
        ),
    )
    .unwrap();
    ssh::serve(pool.clone(), host, listener, storage.clone());
    let mut ids = Vec::new();
    for path in ["dev/team/demo", "dev/team/other"] {
        let id = db::project_id(&pool, path).await.unwrap().unwrap();
        seed_main(&bigit_git::repo::ensure_at(&storage.0, id).unwrap()).await;
        ids.push(id);
    }
    let parsed =
        bigit_git::parse_ssh("deploy", &key.public_key().to_openssh().unwrap(), None).unwrap();
    let deploy = bigit_db::deploy_keys::add(
        &pool,
        ids[0],
        owner,
        bigit_db::deploy_keys::NewKey {
            title: "ci",
            key_type: &parsed.key_type,
            public_key: &parsed.public_key,
            fingerprint: &parsed.fingerprint,
            expiry: None,
            can_push: false,
        },
    )
    .await
    .unwrap()
    .unwrap();
    let own = format!("ssh://git@{addr}/dev/team/demo.git");
    assert!(clone_git(root, &own, "own", None).await);
    let output = greeting(root, addr, "-T").await;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"Welcome to BiGit, Anonymous!\n");
    assert!(
        !clone_git(
            root,
            &format!("ssh://git@{addr}/dev/team/other.git"),
            "other",
            None
        )
        .await
    );
    assert!(
        !clone_git(
            root,
            &format!("ssh://git@{addr}/dev/team/demo.wiki.git"),
            "wiki",
            None
        )
        .await
    );
    let used = bigit_db::deploy_keys::list(&pool, ids[0], 0, 10)
        .await
        .unwrap();
    assert!(used[0].last_used_at.is_some());
    // The key's bot is a member of this project only, never of the group.
    assert!(
        !ns::members(&pool, "group", group.id, 0, 100)
            .await
            .unwrap()
            .iter()
            .any(|m| m.username.starts_with("deploy_"))
    );
    assert!(
        bigit_db::deploy_keys::remove(&pool, ids[0], owner, deploy.id)
            .await
            .unwrap()
    );
    assert!(!clone_git(root, &own, "removed", None).await);
}

/// Git sends the password with every request: correct ones never use up the limit, wrong
/// ones still do, and an exhausted limit refuses even the correct password.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn only_failed_passwords_use_up_the_git_limit(pool: PgPool) {
    let user = signed_in(&pool, false, false).await.user_id;
    let password = bigit_crypto::token().unwrap();
    let hash = bigit_crypto::hash_password(password.clone()).await.unwrap();
    sqlx::query!(
        "UPDATE users SET password_hash=$2,email_verified_at=now() WHERE id=$1",
        user,
        hash.expose_secret()
    )
    .execute(&pool)
    .await
    .unwrap();
    let name = bigit_db::registry::active_user(&pool, user)
        .await
        .unwrap()
        .unwrap();
    let wrong = bigit_crypto::token().unwrap();
    let attempt = |secret: &SecretString| {
        crate::refs::basic(&pool, &name, secret.clone(), "192.0.2.1", true, 0)
    };
    for _ in 0..25 {
        assert_eq!(attempt(&password).await, Ok(user));
    }
    for _ in 0..5 {
        assert_eq!(attempt(&wrong).await, Err(Status::UNAUTHORIZED));
    }
    // A success returns its own attempt only, never the failures before it.
    assert_eq!(attempt(&password).await, Ok(user));
    for _ in 0..5 {
        assert_eq!(attempt(&wrong).await, Err(Status::UNAUTHORIZED));
    }
    for secret in [&wrong, &password] {
        assert_eq!(attempt(secret).await, Err(Status::TOO_MANY_REQUESTS));
    }
}

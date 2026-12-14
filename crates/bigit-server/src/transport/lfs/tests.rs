use super::*;
use crate::transport::tests::{credential, generate, setup};
use axum::Extension;
use bigit_db::namespaces as ns;
use secrecy::ExposeSecret;
use sha2::{Digest, Sha256};
use std::path::Path;
use tokio::net::TcpListener;
use tower::ServiceExt;

const ORIGIN: &str = "http://lfs.test";

fn router(pool: &PgPool, storage: &Path) -> Router {
    crate::identity::tests::master_key();
    register_at(Router::new(), Storage(storage.into()))
        .layer(Extension(pool.clone()))
        .layer(Extension(Origin(ORIGIN.into())))
}

struct Reply {
    status: Status,
    headers: HeaderMap,
    body: Vec<u8>,
}
impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    auth: Option<&str>,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> Reply {
    let mut builder = axum::http::Request::builder().method(method).uri(uri);
    if let Some(auth) = auth {
        builder = builder.header("authorization", auth);
    }
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let response = app
        .clone()
        .oneshot(builder.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), 64 << 20)
        .await
        .unwrap()
        .to_vec();
    Reply {
        status,
        headers,
        body,
    }
}

fn oid(content: &[u8]) -> String {
    format!("{:x}", Sha256::digest(content))
}

async fn batch(
    app: &Router,
    path: &str,
    auth: Option<&str>,
    operation: &str,
    objects: Value,
) -> Reply {
    let body = json!({ "operation": operation, "transfers": ["basic"], "objects": objects });
    call(
        app,
        "POST",
        &format!("/{path}.git/info/lfs/objects/batch"),
        auth,
        &[("content-type", CONTENT_TYPE), ("accept", CONTENT_TYPE)],
        body.to_string().into_bytes(),
    )
    .await
}

/// The action's path (the origin is fixed in tests) and its authorization header.
fn action(reply: &Reply, index: usize, name: &str) -> (String, String) {
    let action = &reply.json()["objects"][index]["actions"][name];
    let href = action["href"].as_str().unwrap();
    assert!(href.starts_with(ORIGIN), "{href}");
    (
        href[ORIGIN.len()..].to_owned(),
        action["header"]["Authorization"]
            .as_str()
            .unwrap()
            .to_owned(),
    )
}

async fn upload(app: &Router, path: &str, auth: &str, content: &[u8]) -> Reply {
    let objects = json!([{ "oid": oid(content), "size": content.len() }]);
    let reply = batch(app, path, Some(auth), "upload", objects).await;
    assert_eq!(reply.status, Status::OK);
    let (href, header) = action(&reply, 0, "upload");
    call(
        app,
        "PUT",
        &href,
        Some(&header),
        &[("content-type", "application/octet-stream")],
        content.to_vec(),
    )
    .await
}

async fn member(pool: &PgPool, owner: i64, project: i64, level: i16) -> (i64, String) {
    let user = crate::identity::tests::signed_in(pool, false, false)
        .await
        .user_id;
    if level > 0 {
        ns::add_member(pool, owner, "project", project, user, level)
            .await
            .unwrap()
            .unwrap();
    }
    let auth = credential(pool, user, "api").await;
    (user, auth)
}

async fn project(pool: &PgPool, path: &str) -> i64 {
    db::project_id(pool, path).await.unwrap().unwrap()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn batch_transfer_and_verify_with_project_bound_tokens(pool: PgPool) {
    let (group, owner) = setup(&pool).await;
    let other = ns::create_project(
        &pool,
        owner,
        group,
        "Other".into(),
        "other",
        "private".into(),
    )
    .await
    .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let app = router(&pool, temp.path());
    let auth = credential(&pool, owner, "write_repository").await;
    let content = b"large file content for LFS".repeat(100);
    let id = oid(&content);
    let pointer = json!([{ "oid": id, "size": content.len() }]);

    // Nothing is linked yet.
    let reply = batch(
        &app,
        "dev/team/demo",
        Some(&auth),
        "download",
        pointer.clone(),
    )
    .await;
    assert_eq!(reply.status, Status::OK);
    assert_eq!(
        reply.headers[header::CONTENT_TYPE],
        "application/vnd.git-lfs+json"
    );
    assert_eq!(reply.json()["objects"][0]["error"]["code"], 404);

    let reply = batch(
        &app,
        "dev/team/demo",
        Some(&auth),
        "upload",
        pointer.clone(),
    )
    .await;
    assert_eq!(reply.json()["transfer"], "basic");
    assert_eq!(reply.json()["objects"][0]["authenticated"], true);
    let (href, token) = action(&reply, 0, "upload");
    assert!(token.starts_with("RemoteAuth "));
    assert!(!token.contains(auth.trim_start_matches("Basic ")));
    let (verify_href, _) = action(&reply, 0, "verify");

    // Content that does not hash to the oid, a short body, and a lying Content-Length.
    let mut wrong = content.clone();
    wrong[0] ^= 1;
    let put = |body: Vec<u8>, extra: Vec<(&'static str, String)>| {
        let (app, href, token) = (app.clone(), href.clone(), token.clone());
        async move {
            let headers: Vec<(&str, &str)> = extra.iter().map(|(k, v)| (*k, v.as_str())).collect();
            call(&app, "PUT", &href, Some(&token), &headers, body).await
        }
    };
    assert_eq!(
        put(wrong, vec![]).await.status,
        Status::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        put(content[..10].to_vec(), vec![]).await.status,
        Status::UNPROCESSABLE_ENTITY
    );
    let mut longer = content.clone();
    longer.push(b'!');
    assert_eq!(put(longer, vec![]).await.status, Status::BAD_REQUEST);
    assert_eq!(
        put(content.clone(), vec![("content-length", "5".into())])
            .await
            .status,
        Status::BAD_REQUEST
    );
    // Verify fails until the object is stored and linked.
    let verify = |auth: String| {
        let (app, href, body) = (
            app.clone(),
            verify_href.clone(),
            json!({"oid": id, "size": content.len()}),
        );
        async move {
            call(
                &app,
                "POST",
                &href,
                Some(&auth),
                &[],
                body.to_string().into_bytes(),
            )
            .await
        }
    };
    assert_eq!(verify(token.clone()).await.status, Status::NOT_FOUND);
    assert_eq!(put(content.clone(), vec![]).await.status, Status::OK);
    assert_eq!(verify(token.clone()).await.status, Status::OK);

    // Uploaded once: no further transfer.
    let reply = batch(
        &app,
        "dev/team/demo",
        Some(&auth),
        "upload",
        pointer.clone(),
    )
    .await;
    assert!(reply.json()["objects"][0].get("actions").is_none());

    // Download, whole and by range.
    let reply = batch(
        &app,
        "dev/team/demo",
        Some(&auth),
        "download",
        pointer.clone(),
    )
    .await;
    let (href, download) = action(&reply, 0, "download");
    let got = call(&app, "GET", &href, Some(&download), &[], vec![]).await;
    assert_eq!(got.status, Status::OK);
    assert_eq!(got.body, content);
    let part = call(
        &app,
        "GET",
        &href,
        Some(&download),
        &[("range", "bytes=5-9")],
        vec![],
    )
    .await;
    assert_eq!(part.status, Status::PARTIAL_CONTENT);
    assert_eq!(part.body, content[5..10]);
    assert_eq!(
        part.headers[header::CONTENT_RANGE],
        format!("bytes 5-9/{}", content.len()).as_str()
    );
    let beyond = format!("bytes={}-", content.len() + 5);
    let bad = call(
        &app,
        "GET",
        &href,
        Some(&download),
        &[("range", beyond.as_str())],
        vec![],
    )
    .await;
    assert_eq!(bad.status, Status::RANGE_NOT_SATISFIABLE);
    // A download token cannot upload.
    let (upload_href, _) = {
        let reply = batch(
            &app,
            "dev/team/demo",
            Some(&auth),
            "upload",
            json!([{"oid": oid(b"x"), "size": 1}]),
        )
        .await;
        action(&reply, 0, "upload")
    };
    let denied = call(
        &app,
        "PUT",
        &upload_href,
        Some(&download),
        &[],
        b"x".to_vec(),
    )
    .await;
    assert_eq!(denied.status, Status::FORBIDDEN);

    // The same object is not readable from another project, even by its owner, and the
    // token of one project is useless on another.
    let reply = batch(&app, "dev/other", Some(&auth), "download", pointer.clone()).await;
    assert_eq!(reply.json()["objects"][0]["error"]["code"], 404);
    let foreign = call(
        &app,
        "GET",
        &format!("/dev/other.git/info/lfs/objects/{id}"),
        Some(&download),
        &[],
        vec![],
    )
    .await;
    assert_eq!(foreign.status, Status::UNAUTHORIZED);
    let basic = call(
        &app,
        "GET",
        &format!("/dev/other.git/info/lfs/objects/{id}"),
        Some(&auth),
        &[],
        vec![],
    )
    .await;
    assert_eq!(basic.status, Status::NOT_FOUND);
    // Linking it there needs the content again.
    assert_eq!(
        upload(&app, "dev/other", &auth, &content).await.status,
        Status::OK
    );
    let reply = batch(&app, "dev/other", Some(&auth), "download", pointer).await;
    assert!(reply.json()["objects"][0]["actions"]["download"].is_object());
    let usage = store::project(&pool, other.id).await.unwrap().unwrap();
    assert_eq!((usage.objects, usage.size), (1, content.len() as i64));

    // Forged and tampered tokens.
    let tampered = format!("{download}x");
    for forged in ["RemoteAuth abc", "RemoteAuth ", tampered.as_str()] {
        let reply = call(&app, "GET", &href, Some(forged), &[], vec![]).await;
        assert_eq!(reply.status, Status::UNAUTHORIZED, "{forged}");
        assert!(reply.headers.contains_key("lfs-authenticate"));
    }
    let expired = {
        let key = crate::identity::tests::master_key();
        let grant = serde_json::to_vec(&Grant {
            u: owner,
            w: false,
            e: now() - 1,
        })
        .unwrap();
        let project = project(&pool, "dev/team/demo").await;
        let sealed = key.seal_column("lfs", "token", project, &grant).unwrap();
        format!("RemoteAuth {}", URL_SAFE_NO_PAD.encode(sealed))
    };
    assert_eq!(
        call(&app, "GET", &href, Some(&expired), &[], vec![])
            .await
            .status,
        Status::UNAUTHORIZED
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn batch_requests_are_validated(pool: PgPool) {
    let (_, owner) = setup(&pool).await;
    let temp = tempfile::tempdir().unwrap();
    let app = router(&pool, temp.path());
    let auth = credential(&pool, owner, "api").await;
    let post = |body: Value| {
        let (app, auth) = (app.clone(), auth.clone());
        async move {
            call(
                &app,
                "POST",
                "/dev/team/demo.git/info/lfs/objects/batch",
                Some(&auth),
                &[],
                body.to_string().into_bytes(),
            )
            .await
        }
    };
    let good = json!({"oid": oid(b"a"), "size": 1});
    assert_eq!(
        post(json!({"operation":"delete","objects":[good]}))
            .await
            .status,
        Status::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        post(json!({"operation":"upload","objects":[good],"hash_algo":"sha512"}))
            .await
            .status,
        Status::CONFLICT
    );
    assert_eq!(
        post(json!({"operation":"upload","objects":[good],"transfers":["tus"]}))
            .await
            .status,
        Status::UNPROCESSABLE_ENTITY
    );
    let many: Vec<Value> = (0..1001)
        .map(|i| json!({"oid": oid(&i.to_string().into_bytes()), "size": 1}))
        .collect();
    assert_eq!(
        post(json!({"operation":"upload","objects":many}))
            .await
            .status,
        Status::PAYLOAD_TOO_LARGE
    );
    let reply = post(json!({"operation":"upload","objects":[
        {"oid":"XYZ","size":1},
        {"oid": oid(b"b"), "size": -1},
        {"oid": oid(b"c"), "size": limits().0 + 1},
        good
    ]}))
    .await;
    assert_eq!(reply.status, Status::OK);
    let objects = reply.json()["objects"].clone();
    for i in 0..3 {
        assert_eq!(objects[i]["error"]["code"], 422, "{i}");
    }
    assert!(objects[3]["actions"]["upload"].is_object());
    assert_eq!(
        post(json!({"operation":"upload"})).await.json()["objects"],
        json!([])
    );
    assert_eq!(
        call(
            &app,
            "POST",
            "/dev/team/demo.git/info/lfs/objects/batch",
            Some(&auth),
            &[],
            b"{".to_vec()
        )
        .await
        .status,
        Status::UNPROCESSABLE_ENTITY
    );
    // The project quota counts every linked object.
    let id = project(&pool, "dev/team/demo").await;
    let big = oid(b"pretend");
    assert_eq!(
        store::link(&pool, id, &big, limits().1).await.unwrap(),
        store::Link::Linked
    );
    assert_eq!(
        post(json!({"operation":"upload","objects":[good]}))
            .await
            .status,
        Status::INSUFFICIENT_STORAGE
    );
    assert_eq!(
        store::link(&pool, id, &big, 5).await.unwrap(),
        store::Link::SizeConflict
    );
    // Unknown LFS routes.
    for (method, path) in [
        ("GET", "/dev/team/demo.git/info/lfs/objects/batch"),
        ("PUT", "/dev/team/demo.git/info/lfs/objects/zz/1"),
        ("GET", "/dev/team/demo.git/info/lfs/objects/../../x"),
        ("DELETE", "/dev/team/demo.git/info/lfs/locks/1"),
        ("GET", "/dev/../demo.git/info/lfs/locks"),
    ] {
        assert_eq!(
            call(&app, method, path, Some(&auth), &[], vec![])
                .await
                .status,
            Status::NOT_FOUND,
            "{method} {path}"
        );
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn credentials_and_roles_follow_git_over_http(pool: PgPool) {
    let _guard = crate::identity::tests::argon_serial().await;
    let (_, owner) = setup(&pool).await;
    let temp = tempfile::tempdir().unwrap();
    let app = router(&pool, temp.path());
    let id = project(&pool, "dev/team/demo").await;
    let objects = json!([{ "oid": oid(b"z"), "size": 1 }]);
    let check = |auth: Option<String>, operation: &'static str, expected: Status| {
        let (app, objects) = (app.clone(), objects.clone());
        async move {
            let reply = batch(&app, "dev/team/demo", auth.as_deref(), operation, objects).await;
            assert_eq!(reply.status, expected, "{operation} {auth:?}");
            reply
        }
    };
    // Anonymous: asked for credentials.
    let reply = check(None, "download", Status::UNAUTHORIZED).await;
    assert_eq!(reply.headers["lfs-authenticate"], "Basic realm=\"BiGit\"");
    // No access: hidden, for both operations.
    let (_, stranger) = member(&pool, owner, id, 0).await;
    check(Some(stranger.clone()), "download", Status::NOT_FOUND).await;
    check(Some(stranger), "upload", Status::NOT_FOUND).await;
    // Reporter: download only.
    let (_, reporter) = member(&pool, owner, id, 20).await;
    check(Some(reporter.clone()), "download", Status::OK).await;
    check(Some(reporter), "upload", Status::FORBIDDEN).await;
    // Developer: both.
    let (_, developer) = member(&pool, owner, id, 30).await;
    check(Some(developer.clone()), "download", Status::OK).await;
    check(Some(developer), "upload", Status::OK).await;
    // A read-only token cannot upload; a wrong password is a challenge.
    let read_only = credential(&pool, owner, "read_repository").await;
    check(Some(read_only.clone()), "download", Status::OK).await;
    check(Some(read_only), "upload", Status::UNAUTHORIZED).await;
    let wrong = format!("Basic {}", STANDARD.encode("nobody:bgt_invalid"));
    check(Some(wrong), "download", Status::UNAUTHORIZED).await;
    // CI job tokens are read-only.
    let job = crate::tokens::issue_secret("bgj_").unwrap();
    let raw = job.expose_secret();
    let pipeline = sqlx::query_scalar!(
        "INSERT INTO ci_pipelines(project_id,iid,ref,sha,source,status,info,user_id)
        VALUES($1,1,'main',repeat('a',40),'push','running','{}',$2) RETURNING id",
        id,
        owner
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let stage = sqlx::query_scalar!("INSERT INTO ci_stages(pipeline_id,name,position,status) VALUES($1,'test',0,'running') RETURNING id", pipeline)
        .fetch_one(&pool).await.unwrap();
    let job_id = sqlx::query_scalar!("INSERT INTO ci_jobs(pipeline_id,project_id,stage_id,stage_position,name,status,when_,spec,user_id)
        VALUES($1,$2,$3,0,'build','running','on_success','{}',$4) RETURNING id", pipeline, id, stage, owner)
        .fetch_one(&pool).await.unwrap();
    sqlx::query!("INSERT INTO repository_tokens(project_id,user_id,kind,name,token_hash,token_prefix,scopes,job_id,expires_at)
        VALUES($1,$2,'job','build',$3,$4,ARRAY['read_repository'],$5,now()+interval '1 hour')",
        id, owner, &bigit_crypto::digest(raw)[..], &raw[..8], job_id)
        .execute(&pool).await.unwrap();
    let job = format!(
        "Basic {}",
        STANDARD.encode(format!("gitlab-ci-token:{raw}"))
    );
    check(Some(job.clone()), "download", Status::OK).await;
    check(Some(job), "upload", Status::UNAUTHORIZED).await;
    // LFS turned off: refused even for the owner.
    let owner_auth = credential(&pool, owner, "api").await;
    assert!(store::set_enabled(&pool, owner, id, false).await.unwrap());
    let reply = check(Some(owner_auth), "download", Status::NOT_FOUND).await;
    assert_eq!(
        reply.json()["message"],
        "Git LFS is not enabled on this project"
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn file_locks(pool: PgPool) {
    let (_, owner) = setup(&pool).await;
    let temp = tempfile::tempdir().unwrap();
    let app = router(&pool, temp.path());
    let id = project(&pool, "dev/team/demo").await;
    let (alice_id, alice) = member(&pool, owner, id, 30).await;
    let (_, bob) = member(&pool, owner, id, 30).await;
    let (_, reporter) = member(&pool, owner, id, 20).await;
    let (_, maintainer) = member(&pool, owner, id, 40).await;
    let base = "/dev/team/demo.git/info/lfs/locks";
    let post = |path: String, auth: String, body: Value| {
        let app = app.clone();
        async move {
            call(
                &app,
                "POST",
                &path,
                Some(&auth),
                &[],
                body.to_string().into_bytes(),
            )
            .await
        }
    };
    let created = post(
        base.into(),
        alice.clone(),
        json!({"path": "assets/logo.psd"}),
    )
    .await;
    assert_eq!(created.status, Status::CREATED);
    let lock = created.json()["lock"].clone();
    assert_eq!(lock["path"], "assets/logo.psd");
    assert!(lock["id"].is_string());
    let lock_id = lock["id"].as_str().unwrap().to_owned();
    let again = post(base.into(), bob.clone(), json!({"path": "assets/logo.psd"})).await;
    assert_eq!(again.status, Status::CONFLICT);
    assert_eq!(again.json()["lock"]["id"], lock["id"]);
    assert_eq!(
        post(base.into(), reporter.clone(), json!({"path": "x"}))
            .await
            .status,
        Status::FORBIDDEN
    );
    assert_eq!(
        post(base.into(), alice.clone(), json!({"path": ""}))
            .await
            .status,
        Status::BAD_REQUEST
    );
    assert_eq!(
        post(base.into(), alice.clone(), json!({"path": "a\u{0}b"}))
            .await
            .status,
        Status::BAD_REQUEST
    );
    for i in 0..3 {
        assert_eq!(
            post(
                base.into(),
                bob.clone(),
                json!({"path": format!("bob/{i}.bin")})
            )
            .await
            .status,
            Status::CREATED
        );
    }
    // Reporters can list; filters and pages.
    let list = call(
        &app,
        "GET",
        &format!("{base}?path=assets%2Flogo.psd"),
        Some(&reporter),
        &[],
        vec![],
    )
    .await;
    assert_eq!(list.status, Status::OK);
    assert_eq!(list.json()["locks"].as_array().unwrap().len(), 1);
    let list = call(
        &app,
        "GET",
        &format!("{base}?id={lock_id}"),
        Some(&reporter),
        &[],
        vec![],
    )
    .await;
    assert_eq!(list.json()["locks"][0]["path"], "assets/logo.psd");
    let first = call(
        &app,
        "GET",
        &format!("{base}?limit=2"),
        Some(&reporter),
        &[],
        vec![],
    )
    .await;
    assert_eq!(first.json()["locks"].as_array().unwrap().len(), 2);
    let cursor = first.json()["next_cursor"].as_str().unwrap().to_owned();
    let rest = call(
        &app,
        "GET",
        &format!("{base}?limit=2&cursor={cursor}"),
        Some(&reporter),
        &[],
        vec![],
    )
    .await;
    assert_eq!(rest.json()["locks"].as_array().unwrap().len(), 2);
    assert!(rest.json().get("next_cursor").is_none());
    assert_eq!(
        call(
            &app,
            "GET",
            &format!("{base}?limit=0"),
            Some(&reporter),
            &[],
            vec![]
        )
        .await
        .status,
        Status::BAD_REQUEST
    );
    // Verify splits ours and theirs (push needs write access).
    let verify = post(format!("{base}/verify"), alice.clone(), json!({})).await;
    assert_eq!(verify.json()["ours"].as_array().unwrap().len(), 1);
    assert_eq!(verify.json()["theirs"].as_array().unwrap().len(), 3);
    assert_eq!(
        post(format!("{base}/verify"), reporter.clone(), json!({}))
            .await
            .status,
        Status::FORBIDDEN
    );
    // Only the owner unlocks, unless a Maintainer forces it.
    let unlock = format!("{base}/{lock_id}/unlock");
    assert_eq!(
        post(unlock.clone(), bob.clone(), json!({})).await.status,
        Status::FORBIDDEN
    );
    assert_eq!(
        post(unlock.clone(), bob.clone(), json!({"force": true}))
            .await
            .status,
        Status::FORBIDDEN
    );
    let forced = post(unlock.clone(), maintainer.clone(), json!({"force": true})).await;
    assert_eq!(forced.status, Status::OK);
    assert_eq!(forced.json()["lock"]["path"], "assets/logo.psd");
    assert_eq!(
        post(unlock, alice.clone(), json!({})).await.status,
        Status::NOT_FOUND
    );
    let own = post(base.into(), alice.clone(), json!({"path": "mine"}))
        .await
        .json()["lock"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        post(format!("{base}/{own}/unlock"), alice.clone(), json!({}))
            .await
            .status,
        Status::OK
    );
    let _ = alice_id;
    // A lock of another project is not reachable through this one.
    let other = store::create_lock(&pool, id, "other", owner)
        .await
        .unwrap()
        .unwrap();
    let missing = post(
        format!(
            "/dev/team/demo.git/info/lfs/locks/{}/unlock",
            other.id + 1000
        ),
        alice,
        json!({}),
    )
    .await;
    assert_eq!(missing.status, Status::NOT_FOUND);
}

/// Every lock endpoint: anonymous callers are challenged, callers without access (and
/// Guests of a private project) are hidden, Reporters only read and Developers lock.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn lock_endpoints_authorization(pool: PgPool) {
    let (_, owner) = setup(&pool).await;
    let temp = tempfile::tempdir().unwrap();
    let app = router(&pool, temp.path());
    let id = project(&pool, "dev/team/demo").await;
    let lock = store::create_lock(&pool, id, "held.bin", owner)
        .await
        .unwrap()
        .unwrap();
    let (_, stranger) = member(&pool, owner, id, 0).await;
    let (_, guest) = member(&pool, owner, id, 10).await;
    let (_, reporter) = member(&pool, owner, id, 20).await;
    let (_, developer) = member(&pool, owner, id, 30).await;
    let base = "/dev/team/demo.git/info/lfs/locks";
    let unlock = format!("{base}/{}/unlock", lock.id);
    let verify = format!("{base}/verify");
    let cases: [(&str, &str, Value); 4] = [
        ("GET", base, Value::Null),
        ("POST", base, json!({"path": "new.bin"})),
        ("POST", &verify, json!({})),
        ("POST", &unlock, json!({})),
    ];
    for (method, uri, body) in &cases {
        let send = |auth: Option<String>| {
            let app = app.clone();
            let body = if body.is_null() {
                vec![]
            } else {
                body.to_string().into_bytes()
            };
            async move {
                call(&app, method, uri, auth.as_deref(), &[], body)
                    .await
                    .status
            }
        };
        assert_eq!(send(None).await, Status::UNAUTHORIZED, "{method} {uri}");
        assert_eq!(
            send(Some(stranger.clone())).await,
            Status::NOT_FOUND,
            "{method} {uri}"
        );
        assert_eq!(
            send(Some(guest.clone())).await,
            Status::NOT_FOUND,
            "{method} {uri}"
        );
        let read = *method == "GET";
        assert_eq!(
            send(Some(reporter.clone())).await,
            if read { Status::OK } else { Status::FORBIDDEN },
            "{method} {uri}"
        );
        if !uri.ends_with("/unlock") {
            let expected = if read || uri.ends_with("/verify") {
                Status::OK
            } else {
                Status::CREATED
            };
            assert_eq!(
                send(Some(developer.clone())).await,
                expected,
                "{method} {uri}"
            );
        }
    }
    // The lock is untouched by every refused call.
    assert_eq!(
        store::locks(&pool, id, None, None, 0, 10)
            .await
            .unwrap()
            .len(),
        2
    );
}

fn lfs_command(home: &Path, dir: &Path, args: &[&str]) -> std::process::Output {
    let mut cmd = std::process::Command::new("git");
    cmd.current_dir(dir)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LFS_SKIP_PUSH_LOCKS", "1")
        .env_remove("GIT_DIR")
        .args([
            "-c",
            "user.name=Tester",
            "-c",
            "user.email=tester@example.test",
        ])
        .args(args);
    cmd.output().unwrap()
}

fn lfs_ok(home: &Path, dir: &Path, args: &[&str]) -> String {
    let out = lfs_command(home, dir, args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn helper(token: &str) -> String {
    format!("credential.helper=!f() {{ echo username=oauth2; echo password={token}; }}; f")
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn real_git_lfs_push_and_pull(pool: PgPool) {
    let (group, owner) = setup(&pool).await;
    ns::create_project(
        &pool,
        owner,
        group,
        "Other".into(),
        "other",
        "private".into(),
    )
    .await
    .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_path_buf();
    std::fs::write(root.join("gitconfig"), "").unwrap();
    let storage = root.join("repos");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    crate::identity::tests::master_key();
    let app = register_at(Router::new(), Storage(storage.clone()))
        .layer(Extension(pool.clone()))
        .layer(Extension(Origin(format!("http://{addr}"))));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let token = credential(&pool, owner, "write_repository").await;
    let secret = String::from_utf8(STANDARD.decode(token.trim_start_matches("Basic ")).unwrap())
        .unwrap()
        .split_once(':')
        .unwrap()
        .1
        .to_owned();
    let url = format!("http://{addr}/dev/team/demo.git");
    let content: Vec<u8> = (0..200_000u32).flat_map(|i| i.to_le_bytes()).collect();
    let (home, credentials) = (root.clone(), helper(&secret));
    let work = root.join("work");
    let (bare, other_bare) = (
        bigit_git::repo::ensure_at(&storage, project(&pool, "dev/team/demo").await).unwrap(),
        bigit_git::repo::ensure_at(&storage, project(&pool, "dev/other").await).unwrap(),
    );
    let data = content.clone();
    let result = tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(&work).unwrap();
        lfs_ok(&home, &work, &["init", "--quiet", "--initial-branch=main"]);
        lfs_ok(&home, &work, &["lfs", "install", "--local"]);
        lfs_ok(&home, &work, &["lfs", "track", "*.bin"]);
        std::fs::write(work.join("data.bin"), &data).unwrap();
        lfs_ok(&home, &work, &["add", ".gitattributes", "data.bin"]);
        lfs_ok(&home, &work, &["commit", "--quiet", "-m", "lfs"]);
        lfs_ok(&home, &work, &["remote", "add", "origin", &url]);
        lfs_ok(
            &home,
            &work,
            &["-c", &credentials, "lfs", "push", "--all", "origin"],
        );
        // The commits reach the server repositories directly (receive-pack needs the
        // Unix hook channel); the LFS objects only went through the LFS API.
        for target in [&bare, &other_bare] {
            lfs_ok(
                &home,
                &work,
                &[
                    "push",
                    "--quiet",
                    "--no-verify",
                    target.to_str().unwrap(),
                    "main",
                ],
            );
        }
        let clone = |name: &str, remote: &str| {
            lfs_command(
                &home,
                &home,
                &[
                    "-c",
                    &credentials,
                    "-c",
                    "filter.lfs.smudge=git-lfs smudge -- %f",
                    "-c",
                    "filter.lfs.process=git-lfs filter-process",
                    "-c",
                    "filter.lfs.required=true",
                    "clone",
                    "--quiet",
                    remote,
                    name,
                ],
            )
        };
        let pulled = clone("pulled", &url);
        let elsewhere = clone("elsewhere", &url.replace("team/demo", "other"));
        (pulled, elsewhere)
    })
    .await
    .unwrap();
    assert!(
        result.0.status.success(),
        "{}",
        String::from_utf8_lossy(&result.0.stderr)
    );
    assert_eq!(
        std::fs::read(root.join("pulled/data.bin")).unwrap(),
        content
    );
    // The other project holds the same pointer but never received the object.
    let checked_out = std::fs::read(root.join("elsewhere/data.bin")).ok();
    assert!(!result.1.status.success() || checked_out.as_deref() != Some(&content[..]));
    let usage = store::project(&pool, project(&pool, "dev/team/demo").await)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((usage.objects, usage.size), (1, content.len() as i64));
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn ssh_git_lfs_authenticate(pool: PgPool) {
    let (_, owner) = setup(&pool).await;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let storage = Storage(root.join("repos"));
    crate::identity::tests::master_key();
    let id = project(&pool, "dev/team/demo").await;
    let (user, _) = member(&pool, owner, id, 20).await;
    let host = generate(root, "host").await;
    let key = generate(root, "client").await;
    let parsed =
        bigit_git::parse_ssh("lfs", &key.public_key().to_openssh().unwrap(), None).unwrap();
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
    ssh::serve(pool.clone(), host, listener, storage);
    let run = |command: &'static str| {
        let root = root.to_path_buf();
        async move {
            tokio::process::Command::new("ssh")
                .current_dir(&root)
                .args([
                    "-F",
                    "none",
                    "-i",
                    "client",
                    "-o",
                    "BatchMode=yes",
                    "-o",
                    "IdentitiesOnly=yes",
                    "-o",
                    "StrictHostKeyChecking=yes",
                    "-o",
                    "UserKnownHostsFile=known_hosts",
                    "-p",
                    &addr.port().to_string(),
                    "git@127.0.0.1",
                    command,
                ])
                .output()
                .await
                .unwrap()
        }
    };
    let out = run("git-lfs-authenticate dev/team/demo.git download").await;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        reply["href"]
            .as_str()
            .unwrap()
            .ends_with("/dev/team/demo.git/info/lfs")
    );
    assert!(reply["expires_in"].as_i64().unwrap() > 0);
    let header = reply["header"]["Authorization"]
        .as_str()
        .unwrap()
        .to_owned();
    // The header works against the LFS API for this project only, and only for reading.
    let app = router(&pool, root);
    let objects = json!([{ "oid": oid(b"q"), "size": 1 }]);
    assert_eq!(
        batch(
            &app,
            "dev/team/demo",
            Some(&header),
            "download",
            objects.clone()
        )
        .await
        .status,
        Status::OK
    );
    assert_eq!(
        batch(
            &app,
            "dev/team/demo",
            Some(&header),
            "upload",
            objects.clone()
        )
        .await
        .status,
        Status::FORBIDDEN
    );
    // A Reporter gets no upload token; unknown commands and projects are refused.
    for command in [
        "git-lfs-authenticate dev/team/demo.git upload",
        "git-lfs-authenticate dev/nothing.git download",
        "git-lfs-transfer dev/team/demo.git download",
    ] {
        assert!(!run(command).await.status.success(), "{command}");
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn lfs_documents_survive_the_api_envelope(pool: PgPool) {
    let (_, owner) = setup(&pool).await;
    crate::identity::tests::master_key();
    let auth = credential(&pool, owner, "api").await;
    let app = crate::routes::app().layer(Extension(pool.clone()));
    let lock = json!({"path": "a.psd"}).to_string().into_bytes();
    let base = "/dev/team/demo.git/info/lfs/locks";
    assert_eq!(
        call(&app, "POST", base, Some(&auth), &[], lock.clone())
            .await
            .status,
        Status::CREATED
    );
    let conflict = call(&app, "POST", base, Some(&auth), &[], lock).await;
    assert_eq!(conflict.status, Status::CONFLICT);
    assert_eq!(conflict.json()["lock"]["path"], "a.psd");
    let anonymous = call(
        &app,
        "POST",
        "/dev/team/demo.git/info/lfs/objects/batch",
        None,
        &[],
        b"{}".to_vec(),
    )
    .await;
    assert_eq!(anonymous.status, Status::UNAUTHORIZED);
    assert!(anonymous.headers.contains_key(header::WWW_AUTHENTICATE));
    assert_eq!(anonymous.headers[header::CONTENT_TYPE], CONTENT_TYPE);
}

//! Real-client tests: the `npm` and `cargo` binaries against a server.
//!
//! Ignored by default (they need the tools and take a while). Run them with
//!
//! ```text
//! cargo test -p bigit-server real_ -- --ignored --test-threads=1
//! ```
//!
//! By default each test starts the API in process on `127.0.0.1` against its own test
//! database. To run them against a running stack instead (the dev compose), set
//! `BIGIT_CLIENT_TEST_ORIGIN` (e.g. `http://localhost:8080`), `BIGIT_CLIENT_TEST_TOKEN`
//! (a PAT with `api` or `write_package` of a group Maintainer), `BIGIT_CLIENT_TEST_GROUP`
//! (a top-level group path) and `BIGIT_CLIENT_TEST_PROJECT` (the id of a project in that
//! group); package names get a random suffix so runs do not collide. A missing `npm` or
//! `cargo` fails the test: it never passes without running the client.
use super::{Settings, tests};
use axum::Extension;
use bigit_db::PgPool;
use std::{net::SocketAddr, path::Path, process::Output};
use tokio::process::Command;

struct Target {
    origin: String,
    token: String,
    group: String,
    project: i64,
}

/// The server to test: external (environment) or started in process.
async fn target(pool: &PgPool) -> Target {
    if let Ok(origin) = std::env::var("BIGIT_CLIENT_TEST_ORIGIN") {
        let var = |k: &str| {
            std::env::var(k)
                .unwrap_or_else(|_| panic!("{k} must be set with BIGIT_CLIENT_TEST_ORIGIN"))
        };
        return Target {
            origin: origin.trim_end_matches('/').to_owned(),
            token: var("BIGIT_CLIENT_TEST_TOKEN"),
            group: var("BIGIT_CLIENT_TEST_GROUP"),
            project: var("BIGIT_CLIENT_TEST_PROJECT")
                .parse()
                .expect("BIGIT_CLIENT_TEST_PROJECT must be a project id"),
        };
    }
    let f = tests::fixture(pool).await;
    let token = tests::pat(pool, f.maintainer.user_id, &["write_package"]).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let origin = format!("http://{addr}");
    let settings = Settings {
        origin: origin.clone(),
        ..tests::settings()
    };
    let app = crate::routes::app()
        .layer(Extension(settings))
        .layer(Extension(pool.clone()))
        .into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    Target {
        origin,
        token,
        group: f.group,
        project: f.project,
    }
}

fn program(name: &str) -> String {
    if cfg!(windows) && name == "npm" {
        "npm.cmd".into()
    } else {
        name.into()
    }
}

/// Run a client; panics (with its output) when it cannot start or fails.
async fn run(dir: &Path, name: &str, args: &[&str], env: &[(&str, String)]) -> Output {
    let mut cmd = Command::new(program(name));
    cmd.args(args).current_dir(dir).kill_on_drop(true);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().await.unwrap_or_else(|e| {
        panic!("{name} could not be started (is it installed and on PATH?): {e}")
    });
    assert!(
        out.status.success(),
        "{name} {args:?} failed with {}\nstdout:\n{}\nstderr:\n{}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn suffix() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_owned()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
#[ignore = "runs the real npm client; see the module docs"]
async fn real_npm_publish_and_install(pool: PgPool) {
    let t = target(&pool).await;
    let work = tempfile::tempdir().unwrap();
    let name = format!("@{}/client-{}", t.group, suffix());
    let host = t
        .origin
        .trim_start_matches("http://")
        .trim_start_matches("https://");
    let project_registry = format!("{}/api/v1/projects/{}/packages/npm/", t.origin, t.project);
    let instance_registry = format!("{}/api/v1/packages/npm/", t.origin);
    let npmrc = |registry: &str| {
        format!(
            "@{}:registry={registry}\n//{host}/api/v1/projects/{}/packages/npm/:_authToken={}\n//{host}/api/v1/packages/npm/:_authToken={}\n",
            t.group, t.project, t.token, t.token
        )
    };
    let cache = work.path().join("cache");
    let env = |rc: &Path| {
        vec![
            ("npm_config_userconfig", rc.display().to_string()),
            ("npm_config_cache", cache.display().to_string()),
            ("npm_config_update_notifier", "false".into()),
            ("npm_config_fund", "false".into()),
            ("npm_config_audit", "false".into()),
        ]
    };

    // Publish through the project registry.
    let pkg = work.path().join("pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(
        pkg.join("package.json"),
        serde_json::json!({"name": name, "version": "1.0.0", "main": "index.js", "license": "MIT"})
            .to_string(),
    )
    .unwrap();
    std::fs::write(
        pkg.join("index.js"),
        "module.exports = 'hello from bigit';\n",
    )
    .unwrap();
    std::fs::write(pkg.join("README.md"), "# Client test\n").unwrap();
    let publish_rc = work.path().join("publish.npmrc");
    std::fs::write(&publish_rc, npmrc(&project_registry)).unwrap();
    run(&pkg, "npm", &["publish"], &env(&publish_rc)).await;
    std::fs::write(
        pkg.join("package.json"),
        serde_json::json!({"name": name, "version": "1.1.0", "main": "index.js", "license": "MIT"})
            .to_string(),
    )
    .unwrap();
    run(
        &pkg,
        "npm",
        &["publish", "--tag", "next"],
        &env(&publish_rc),
    )
    .await;

    // Install through the instance registry (scope → group → project holding the name).
    let app = work.path().join("app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(
        app.join("package.json"),
        r#"{"name":"app","version":"0.0.0","private":true}"#,
    )
    .unwrap();
    let install_rc = work.path().join("install.npmrc");
    std::fs::write(&install_rc, npmrc(&instance_registry)).unwrap();
    run(
        &app,
        "npm",
        &["install", &format!("{name}@^1.0.0")],
        &env(&install_rc),
    )
    .await;
    let installed = app
        .join("node_modules")
        .join(name.replace('/', std::path::MAIN_SEPARATOR_STR));
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(installed.join("package.json")).unwrap()).unwrap();
    // `latest` is 1.0.0: 1.1.0 was published under `next`.
    assert_eq!(manifest["version"], "1.0.0");
    assert_eq!(
        std::fs::read_to_string(installed.join("index.js")).unwrap(),
        "module.exports = 'hello from bigit';\n"
    );
    let lock = std::fs::read_to_string(app.join("package-lock.json")).unwrap();
    assert!(lock.contains("\"integrity\": \"sha512-"));

    // dist-tag and view round trips through the client.
    let out = run(&app, "npm", &["dist-tag", "ls", &name], &env(&install_rc)).await;
    let tags = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        tags.contains("latest: 1.0.0") && tags.contains("next: 1.1.0"),
        "{tags}"
    );
    let out = run(
        &app,
        "npm",
        &["view", &name, "versions", "--json"],
        &env(&install_rc),
    )
    .await;
    let versions: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(versions, serde_json::json!(["1.0.0", "1.1.0"]));
    let out = run(
        &app,
        "npm",
        &["whoami"],
        &[
            env(&install_rc),
            vec![("npm_config_registry", instance_registry.clone())],
        ]
        .concat(),
    )
    .await;
    assert!(!String::from_utf8_lossy(&out.stdout).trim().is_empty());
    // Deprecate (the token belongs to a Maintainer) and unpublish one version.
    run(
        &app,
        "npm",
        &["deprecate", &format!("{name}@1.0.0"), "use 1.1"],
        &env(&install_rc),
    )
    .await;
    let out = run(
        &app,
        "npm",
        &["view", &format!("{name}@1.0.0"), "deprecated"],
        &env(&install_rc),
    )
    .await;
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "use 1.1");
    run(
        &app,
        "npm",
        &["unpublish", &format!("{name}@1.1.0")],
        &env(&install_rc),
    )
    .await;
    let out = run(
        &app,
        "npm",
        &["view", &name, "versions", "--json"],
        &env(&install_rc),
    )
    .await;
    let versions: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        versions == serde_json::json!(["1.0.0"]) || versions == serde_json::json!("1.0.0"),
        "{versions}"
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
#[ignore = "runs the real cargo client; see the module docs"]
async fn real_cargo_publish_and_fetch(pool: PgPool) {
    let t = target(&pool).await;
    let work = tempfile::tempdir().unwrap();
    let home = work.path().join("cargo-home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join("config.toml"),
        format!(
            "[registries.bigit]\nindex = \"sparse+{}/api/v1/packages/cargo/{}/index/\"\ncredential-provider = \"cargo:token\"\n\n[net]\nretry = 0\n",
            t.origin, t.group
        ),
    )
    .unwrap();
    let project_path = if std::env::var("BIGIT_CLIENT_TEST_ORIGIN").is_ok() {
        // External mode: let the server choose (the token's group `packages` project).
        String::new()
    } else {
        "\n[package.metadata.bigit]\nproject = \"app\"\n".into()
    };
    let lib = format!("bigit_client_{}", suffix());
    let target_dir = work.path().join("target");
    let env = vec![
        ("CARGO_HOME", home.display().to_string()),
        ("CARGO_REGISTRIES_BIGIT_TOKEN", t.token.clone()),
        ("CARGO_TARGET_DIR", target_dir.display().to_string()),
        ("CARGO_TERM_COLOR", "never".into()),
    ];

    // The library, published with a README and a feature using `dep:`-less syntax.
    let a = work.path().join("a");
    std::fs::create_dir_all(a.join("src")).unwrap();
    std::fs::write(
        a.join("Cargo.toml"),
        format!(
            "[package]\nname = \"{lib}\"\nversion = \"0.1.0\"\nedition = \"2021\"\nlicense = \"MIT\"\ndescription = \"client test\"\nreadme = \"README.md\"\npublish = [\"bigit\"]\n\n[features]\nextra = []\n{project_path}\n[workspace]\n"
        ),
    )
    .unwrap();
    std::fs::write(a.join("README.md"), "# Client test\n").unwrap();
    std::fs::write(
        a.join("src/lib.rs"),
        "pub fn greet() -> &'static str { \"hello from bigit\" }\n",
    )
    .unwrap();
    run(
        &a,
        "cargo",
        &["publish", "--registry", "bigit", "--allow-dirty"],
        &env,
    )
    .await;
    // A second version, then yank it.
    let toml = std::fs::read_to_string(a.join("Cargo.toml")).unwrap();
    std::fs::write(
        a.join("Cargo.toml"),
        toml.replace("version = \"0.1.0\"", "version = \"0.1.1\""),
    )
    .unwrap();
    run(
        &a,
        "cargo",
        &["publish", "--registry", "bigit", "--allow-dirty"],
        &env,
    )
    .await;
    run(
        &a,
        "cargo",
        &["yank", "--registry", "bigit", "--version", "0.1.1", &lib],
        &env,
    )
    .await;

    // A dependent crate resolves (skipping the yanked version), fetches and builds.
    let b = work.path().join("b");
    std::fs::create_dir_all(b.join("src")).unwrap();
    std::fs::write(
        b.join("Cargo.toml"),
        format!(
            "[package]\nname = \"dependent\"\nversion = \"0.0.0\"\nedition = \"2021\"\npublish = false\n\n[dependencies]\n{lib} = {{ version = \"0.1\", registry = \"bigit\" }}\n\n[workspace]\n"
        ),
    )
    .unwrap();
    std::fs::write(
        b.join("src/main.rs"),
        format!("fn main() {{ println!(\"{{}}\", {lib}::greet()); }}\n"),
    )
    .unwrap();
    run(&b, "cargo", &["fetch"], &env).await;
    let lock = std::fs::read_to_string(b.join("Cargo.lock")).unwrap();
    assert!(
        lock.contains(&format!("name = \"{lib}\"\nversion = \"0.1.0\"")),
        "{lock}"
    );
    assert!(lock.contains("checksum = "));
    let out = run(&b, "cargo", &["run", "--offline", "-q"], &env).await;
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "hello from bigit"
    );
    // Search goes through the web API.
    let out = run(&b, "cargo", &["search", "--registry", "bigit", &lib], &env).await;
    assert!(String::from_utf8_lossy(&out.stdout).contains(&format!("{lib} = \"0.1.0\"")));
}

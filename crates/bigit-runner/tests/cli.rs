//! The `register` and `verify` commands of the binary against the mock server. The
//! development compose entrypoint (deploy/docker/runner-entrypoint.sh) relies on the flags
//! and on `verify` reporting a rejected token as `server answered 403`.

mod common;

use bigit_runner::config::Config;
use bigit_runner::protocol::PullPolicy;
use common::start;
use std::path::Path;
use std::process::{Command, Output};

async fn runner(config: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bigit-runner"));
    cmd.arg("--config")
        .arg(config)
        .args(args)
        .env_remove("BIGIT_REGISTRATION_TOKEN")
        .env_remove("BIGIT_RUNNER_CONFIG");
    tokio::task::spawn_blocking(move || cmd.output().unwrap())
        .await
        .unwrap()
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[tokio::test]
async fn register_writes_docker_settings_for_an_isolated_daemon() {
    let mock = start("127.0.0.1:0").await;
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let reg = dir.path().join("registration-token");
    std::fs::write(&reg, "bgrt_testregistration\n").unwrap();
    let url = mock.url();
    let reg_arg = reg.to_str().unwrap();
    let base = [
        "register",
        "--url",
        url.as_str(),
        "--registration-token-file",
        reg_arg,
        "--name",
        "dev",
        "--description",
        "dev runner",
        "--executor",
        "docker",
        "--tags",
        "docker,linux",
    ];

    // Invalid Docker settings are refused before the server is contacted.
    for bad in [
        &["--extra-hosts", "no-ip-here"][..],
        &["--helper-server-url", "http://10.0.0.5:8080"],
        &["--concurrent", "0"],
    ] {
        let out = runner(&config, &[&base[..], bad].concat()).await;
        assert!(!out.status.success(), "{bad:?}: {}", text(&out));
    }
    assert!(mock.with(|s| s.registered.is_empty()));
    assert!(!config.exists());

    let out = runner(
        &config,
        &[
            &base[..],
            &[
                "--concurrent",
                "2",
                "--docker-host",
                "unix:///run/bigit-dind/docker.sock",
                "--helper-image",
                "bigit-runner-helper:dev",
                "--helper-server-url",
                "https://bigit.ci.internal/",
                "--extra-hosts",
                "bigit.ci.internal:10.213.250.10, other:host-gateway",
            ],
        ]
        .concat(),
    )
    .await;
    assert!(out.status.success(), "{}", text(&out));
    assert!(!text(&out).contains("bgr_testrunnertoken"), "token printed");
    let sent = mock.with(|s| s.registered[0].clone());
    assert_eq!(sent["tags"], serde_json::json!(["docker", "linux"]));
    assert_eq!(sent["run_untagged"], false);
    assert_eq!(sent["executors"], serde_json::json!(["docker"]));
    assert_eq!(sent["max_concurrent"], 2);

    let cfg = Config::load(&config).unwrap();
    assert_eq!(cfg.concurrent, 2);
    let r = &cfg.runners[0];
    assert_eq!(r.name, "dev");
    assert_eq!(r.read_token().unwrap().expose(), "bgr_testrunnertoken");
    let d = r.docker();
    assert_eq!(
        d.host.as_deref(),
        Some("unix:///run/bigit-dind/docker.sock")
    );
    assert_eq!(d.helper_image, "bigit-runner-helper:dev");
    assert_eq!(d.helper_pull_policy, PullPolicy::Never);
    assert_eq!(
        d.helper_server_url.as_deref(),
        Some("https://bigit.ci.internal")
    );
    assert_eq!(
        d.extra_hosts,
        vec!["bigit.ci.internal:10.213.250.10", "other:host-gateway"]
    );
    assert_eq!(d.user, "1000:1000");
    assert!(!d.privileged && !d.allow_docker_socket);

    // `concurrent` belongs to the file; a second runner cannot change it.
    let out = runner(
        &config,
        &[&base[..], &["--name", "second", "--concurrent", "3"]].concat(),
    )
    .await;
    assert!(!out.status.success());

    let out = runner(&config, &["verify", "--name", "dev"]).await;
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("dev: ok"));
    // The server forgot the runner (e.g. a fresh database).
    mock.with(|s| s.runner_token = "bgr_someotherrunner".into());
    let out = runner(&config, &["verify", "--name", "dev"]).await;
    assert!(!out.status.success());
    assert!(text(&out).contains("server answered 403"), "{}", text(&out));
}

#[tokio::test]
async fn docker_flags_need_the_docker_executor() {
    let mock = start("127.0.0.1:0").await;
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let reg = dir.path().join("registration-token");
    std::fs::write(&reg, "bgrt_testregistration\n").unwrap();
    let url = mock.url();
    let out = runner(
        &config,
        &[
            "register",
            "--url",
            url.as_str(),
            "--registration-token-file",
            reg.to_str().unwrap(),
            "--executor",
            "shell",
            "--trusted-projects-only",
            "--name",
            "s",
            "--docker-host",
            "unix:///x.sock",
        ],
    )
    .await;
    assert!(!out.status.success());
    assert!(
        text(&out).contains("docker executor only"),
        "{}",
        text(&out)
    );
    assert!(mock.with(|s| s.registered.is_empty()));
}

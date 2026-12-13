//! Helper phases run in-process (as the shell executor does) against the mock
//! server: git fetch over HTTP with the scoped auth header, cache round trip,
//! dependency artifacts and artifact upload.

mod common;

use bigit_runner::helper::{self, GitRequest, HelperAction, HelperRequest, Log};
use bigit_runner::protocol::{
    Artifact, ArtifactFile, ArtifactReports, Cache, CachePolicy, Dependency, GitStrategy,
    SubmoduleStrategy, When,
};
use bigit_runner::secret::Secret;
use common::*;
use std::io::Read;
use std::sync::Mutex;

#[derive(Default)]
struct VecLog(Mutex<Vec<u8>>);

impl Log for VecLog {
    fn raw(&self, data: &[u8]) {
        self.0.lock().unwrap().extend_from_slice(data);
    }
}

impl VecLog {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

fn request(mock: &Mock, dir: &std::path::Path, action: HelperAction) -> HelperRequest {
    HelperRequest {
        action,
        server_url: mock.url(),
        ca_pem: None,
        job_id: 1,
        project_id: 7,
        token: Secret::new("bgj_jobtoken1abcdef"),
        project_dir: dir.join("builds/team/api").to_string_lossy().into_owned(),
        tmp_dir: dir
            .join("builds/team/api.tmp")
            .to_string_lossy()
            .into_owned(),
        git: None,
        cache: vec![],
        dependencies: vec![],
        artifacts: vec![],
        job_succeeded: true,
        max_artifact_size: 1 << 30,
        max_extract_size: 1 << 30,
        wait_for: vec![],
        wait_timeout: 0,
        build_user: None,
    }
}

#[tokio::test]
async fn prepare_and_finish_round_trip() {
    let mock = start("127.0.0.1:0").await;
    let dir = tempfile::tempdir().unwrap();
    mock.with(|s| {
        s.job_tokens.insert(1, "bgj_jobtoken1abcdef".into());
    });

    // A dependency artifact archive served by the mock.
    let dep_src = dir.path().join("dep");
    std::fs::create_dir_all(dep_src.join("target/release")).unwrap();
    std::fs::write(dep_src.join("target/release/app"), "binary").unwrap();
    let zip_path = dir.path().join("dep.zip");
    bigit_runner::archive::write_zip(
        &dep_src,
        &[
            "target".into(),
            "target/release".into(),
            "target/release/app".into(),
        ],
        &zip_path,
    )
    .unwrap();
    let zip_bytes = std::fs::read(&zip_path).unwrap();
    mock.with(|s| s.artifacts.insert(9870, zip_bytes));

    // A git repository served over dumb HTTP, when git is installed.
    let repo = make_repo(&dir.path().join("repo"));
    if let Some((bare, _)) = &repo {
        mock.with(|s| s.git_root = Some(("team/api".into(), bare.clone())));
    } else {
        eprintln!("git not available: skipping the git part");
    }

    let mut req = request(&mock, dir.path(), HelperAction::Prepare);
    req.git = repo.as_ref().map(|(_, sha)| GitRequest {
        url: format!("{}/team/api.git", mock.url()),
        git_ref: "main".into(),
        sha: sha.clone(),
        refspecs: vec!["+refs/heads/main:refs/remotes/origin/main".into()],
        depth: 0,
        strategy: GitStrategy::Fetch,
        submodule_strategy: SubmoduleStrategy::None,
    });
    req.cache = vec![Cache {
        key: "cargo-abc123".into(),
        paths: vec!["target/".into(), ".cargo/".into()],
        policy: CachePolicy::PullPush,
        when: When::OnSuccess,
    }];
    req.dependencies = vec![Dependency {
        job_id: 9870,
        name: "build".into(),
        artifact_file: Some(ArtifactFile { size: 10 }),
    }];
    let log = VecLog::default();
    helper::run(&req, &log)
        .await
        .unwrap_or_else(|e| panic!("{e}\n{}", log.text()));
    let project = std::path::PathBuf::from(&req.project_dir);
    if repo.is_some() {
        assert_eq!(
            std::fs::read_to_string(project.join("README.md")).unwrap(),
            "hello from the repo\n"
        );
        let config = std::fs::read_to_string(project.join(".git/config")).unwrap();
        assert!(
            !config.contains("bgj_"),
            "token must not be stored in .git/config"
        );
        let (requests, unauthorized) = mock.with(|s| (s.git_requests, s.git_unauthorized));
        assert!(requests > 0);
        assert_eq!(
            unauthorized, 0,
            "every git request carried the job token header"
        );
    }
    assert!(log.text().contains("No cache found for cargo-abc123"));
    assert_eq!(
        std::fs::read_to_string(project.join("target/release/app")).unwrap(),
        "binary"
    );

    // The job produced more files: cache and artifacts are uploaded.
    std::fs::create_dir_all(project.join(".cargo/registry")).unwrap();
    std::fs::write(project.join(".cargo/registry/index"), "idx").unwrap();
    std::fs::write(project.join("report.xml"), "<testsuite/>").unwrap();
    let mut fin = request(&mock, dir.path(), HelperAction::Finish);
    fin.cache = req.cache.clone();
    fin.artifacts = vec![Artifact {
        name: Some("default".into()),
        paths: vec!["target/release/app".into(), "missing/".into()],
        exclude: vec![],
        when: When::OnSuccess,
        expire_in: Some("1 week".into()),
        reports: ArtifactReports {
            junit: vec!["report.xml".into()],
        },
    }];
    let log = VecLog::default();
    helper::run(&fin, &log)
        .await
        .unwrap_or_else(|e| panic!("{e}\n{}", log.text()));
    let uploads = mock.with(|s| s.uploads.clone());
    assert_eq!(uploads.len(), 2, "{}", log.text());
    let archive = &uploads[0];
    assert_eq!(archive.file_name, "default.zip");
    assert!(archive.query.contains("artifact_type=archive"));
    assert!(archive.query.contains("artifact_format=zip"));
    assert!(
        archive.query.contains("expire_in=1+week") || archive.query.contains("expire_in=1%20week")
    );
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(archive.data.clone())).unwrap();
    let mut s = String::new();
    z.by_name("target/release/app")
        .unwrap()
        .read_to_string(&mut s)
        .unwrap();
    assert_eq!(s, "binary");
    let junit = &uploads[1];
    assert!(junit.query.contains("artifact_type=junit"));
    assert!(junit.query.contains("artifact_format=gzip"));
    let mut s = String::new();
    flate2::read::MultiGzDecoder::new(&junit.data[..])
        .read_to_string(&mut s)
        .unwrap();
    assert_eq!(s, "<testsuite/>");
    assert!(log.text().contains("missing/: no matching files"));

    // The cache was stored and restores into a fresh directory.
    assert!(mock.with(|s| s.cache.contains_key(&(7, "cargo-abc123".to_owned()))));
    let dir2 = tempfile::tempdir().unwrap();
    let mut again = request(&mock, dir2.path(), HelperAction::Prepare);
    again.cache = req.cache.clone();
    let log = VecLog::default();
    helper::run(&again, &log).await.unwrap();
    let p2 = std::path::PathBuf::from(&again.project_dir);
    assert_eq!(
        std::fs::read_to_string(p2.join(".cargo/registry/index")).unwrap(),
        "idx"
    );
    assert!(
        log.text()
            .contains("Successfully extracted cache cargo-abc123")
    );
}

#[tokio::test]
async fn missing_dependency_artifacts_fail_the_prepare_phase() {
    let mock = start("127.0.0.1:0").await;
    mock.with(|s| {
        s.job_tokens.insert(1, "bgj_jobtoken1abcdef".into());
    });
    let dir = tempfile::tempdir().unwrap();
    let mut req = request(&mock, dir.path(), HelperAction::Prepare);
    req.dependencies = vec![Dependency {
        job_id: 404,
        name: "gone".into(),
        artifact_file: Some(ArtifactFile { size: 1 }),
    }];
    let log = VecLog::default();
    let err = helper::run(&req, &log).await.unwrap_err();
    assert!(err.to_string().contains("gone"), "{err}");
}

#[tokio::test]
async fn wrong_job_token_cannot_fetch_sources() {
    let mock = start("127.0.0.1:0").await;
    let dir = tempfile::tempdir().unwrap();
    let Some((bare, sha)) = make_repo(&dir.path().join("repo")) else {
        eprintln!("git not available: skipped");
        return;
    };
    mock.with(|s| {
        s.job_tokens.insert(1, "bgj_jobtoken1abcdef".into());
        s.git_root = Some(("team/api".into(), bare));
    });
    let mut req = request(&mock, dir.path(), HelperAction::Prepare);
    req.token = Secret::new("bgj_wrongtoken");
    req.git = Some(GitRequest {
        url: format!("{}/team/api.git", mock.url()),
        git_ref: "main".into(),
        sha,
        refspecs: vec![],
        depth: 0,
        strategy: GitStrategy::Clone,
        submodule_strategy: SubmoduleStrategy::None,
    });
    let log = VecLog::default();
    assert!(helper::run(&req, &log).await.is_err());
    assert!(mock.with(|s| s.git_unauthorized) > 0);
    assert!(!log.text().contains("bgj_wrongtoken"));
}

#[tokio::test]
async fn wait_services_reports_unreachable_ports() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let open = listener.local_addr().unwrap();
    let mock = start("127.0.0.1:0").await;
    let dir = tempfile::tempdir().unwrap();
    let mut req = request(&mock, dir.path(), HelperAction::WaitServices);
    req.wait_for = vec![open.to_string()];
    req.wait_timeout = 2;
    helper::run(&req, &VecLog::default()).await.unwrap();
    drop(listener);
    // Port 1 is outside the ephemeral range. Reconnecting to the freed port could
    // succeed on Linux through a TCP self-connect.
    req.wait_for = vec!["127.0.0.1:1".to_string()];
    let log = VecLog::default();
    assert!(helper::run(&req, &log).await.is_err());
    assert!(log.text().contains("did not accept connections"));
}

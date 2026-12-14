use super::*;
use crate::testing::{GitHttpServer, Mode};
use std::net::Ipv4Addr;

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn git(dir: &Path, args: &[&str]) -> String {
    let out = crate::repo::command(dir)
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "tester@example.test")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "tester@example.test")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A bare `upstream.git` under `root` with one commit on main (holding `blob_size`
/// random-ish bytes) and a tag.
fn upstream(root: &Path, blob_size: usize) -> String {
    let repo = root.join("upstream.git");
    std::fs::create_dir_all(&repo).unwrap();
    git(
        &repo,
        &["init", "--quiet", "--bare", "--initial-branch=main"],
    );
    git(&repo, &["config", "http.receivepack", "true"]);
    let mut data = Vec::with_capacity(blob_size);
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    while data.len() < blob_size {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        data.extend_from_slice(&x.to_le_bytes());
    }
    let path = root.join("blob.bin");
    std::fs::write(&path, &data).unwrap();
    let blob = git(&repo, &["hash-object", "-w", path.to_str().unwrap()]);
    let tree = {
        use std::io::Write;
        let mut child = crate::repo::command(&repo)
            .arg("mktree")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "100644 blob {blob}\tdata.bin").unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout)
            .unwrap()
            .trim()
            .to_owned()
    };
    let commit = git(&repo, &["commit-tree", &tree, "-m", "initial"]);
    git(&repo, &["update-ref", "refs/heads/main", &commit]);
    git(&repo, &["update-ref", "refs/tags/v1", &commit]);
    commit
}

fn local(root: &Path) -> PathBuf {
    crate::repo::ensure_at(&root.join("local"), 1).unwrap()
}

fn remote(url: &str, auth: Option<&Credentials>) -> Remote {
    let url = bigit_core::net::target::parse(url).unwrap();
    let port = url.port_or_known_default().unwrap();
    Remote::new(&url, port, &[LOOPBACK], true, auth).unwrap()
}

fn mirror_specs() -> Vec<String> {
    vec![
        "+refs/heads/*:refs/bigit-mirror/1/heads/*".into(),
        "+refs/tags/*:refs/bigit-mirror/1/tags/*".into(),
    ]
}

fn short() -> Limits {
    Limits {
        timeout: Duration::from_secs(60),
        max_bytes: 64 << 20,
    }
}

#[test]
fn fetch_pins_the_vetted_address_and_never_resolves_the_name() {
    let temp = tempfile::tempdir().unwrap();
    let commit = upstream(temp.path(), 4096);
    let server = GitHttpServer::start(temp.path().into(), Mode::Serve { auth: None });
    let repo = local(temp.path());
    // `.test` names never resolve (RFC 6761): only the pinned address can be reached.
    let url = format!("http://mirror.bigit.test:{}/upstream.git", server.port);
    let r = remote(&url, None);
    r.fetch(&repo, &mirror_specs(), short()).unwrap();
    let refs = refs(&repo, "refs/bigit-mirror/1/").unwrap();
    assert_eq!(
        refs,
        vec![
            ("refs/bigit-mirror/1/heads/main".into(), commit.clone()),
            ("refs/bigit-mirror/1/tags/v1".into(), commit.clone())
        ]
    );
    assert_eq!(
        r.default_branch(&repo, short()).unwrap().as_deref(),
        Some("main")
    );
    // Pinned to an address where nothing listens: the connection fails instead of
    // Git looking the name up again.
    let parsed = bigit_core::net::target::parse(&url).unwrap();
    let elsewhere = Remote::new(
        &parsed,
        server.port,
        &["127.0.0.2".parse().unwrap()],
        true,
        None,
    )
    .unwrap();
    let before = server.requests();
    assert_eq!(
        elsewhere
            .fetch(&repo, &mirror_specs(), short())
            .unwrap_err(),
        RemoteError::Connect
    );
    assert_eq!(server.requests(), before);
}

#[test]
fn redirects_are_not_followed() {
    let temp = tempfile::tempdir().unwrap();
    upstream(temp.path(), 64);
    let internal = GitHttpServer::start(temp.path().into(), Mode::Serve { auth: None });
    let bouncer = GitHttpServer::start(
        temp.path().into(),
        Mode::Redirect(format!(
            "http://127.0.0.1:{}/upstream.git/info/refs?service=git-upload-pack",
            internal.port
        )),
    );
    let repo = local(temp.path());
    let r = remote(
        &format!("http://127.0.0.1:{}/upstream.git", bouncer.port),
        None,
    );
    let err = r.fetch(&repo, &mirror_specs(), short()).unwrap_err();
    assert!(
        matches!(err, RemoteError::Redirect | RemoteError::Failed),
        "{err:?}"
    );
    assert!(bouncer.requests() >= 1);
    assert_eq!(
        internal.requests(),
        0,
        "the redirect target must never be contacted"
    );
    assert!(refs(&repo, "refs/bigit-mirror/").unwrap().is_empty());
}

#[test]
fn credentials_travel_in_a_header_not_the_command_line() {
    let temp = tempfile::tempdir().unwrap();
    upstream(temp.path(), 64);
    let server = GitHttpServer::start(
        temp.path().into(),
        Mode::Serve {
            auth: Some("mirror:s3cret-token".into()),
        },
    );
    let repo = local(temp.path());
    let url = format!("http://127.0.0.1:{}/upstream.git", server.port);
    assert_eq!(
        remote(&url, None)
            .fetch(&repo, &mirror_specs(), short())
            .unwrap_err(),
        RemoteError::Auth
    );
    let wrong = Credentials {
        username: "mirror".into(),
        password: "nope".into(),
    };
    assert_eq!(
        remote(&url, Some(&wrong))
            .fetch(&repo, &mirror_specs(), short())
            .unwrap_err(),
        RemoteError::Auth
    );
    let good = Credentials {
        username: "mirror".into(),
        password: "s3cret-token".into(),
    };
    let r = remote(&url, Some(&good));
    let cmd = r.command(&repo);
    assert!(
        !cmd.get_args().any(
            |a| a.to_string_lossy().contains("s3cret") || a.to_string_lossy().contains("Basic")
        ),
        "no secret in argv"
    );
    assert!(!format!("{r:?} {good:?}").contains("s3cret"));
    r.fetch(&repo, &mirror_specs(), short()).unwrap();
    assert_eq!(refs(&repo, "refs/bigit-mirror/1/").unwrap().len(), 2);
}

#[test]
fn dangerous_transports_are_refused_by_git_itself() {
    let temp = tempfile::tempdir().unwrap();
    upstream(temp.path(), 64);
    let repo = local(temp.path());
    let marker = temp.path().join("pwned");
    let r = remote("https://example.com/x.git", None);
    for url in [
        format!("ext::sh -c touch% {}", marker.display()),
        format!("file://{}", temp.path().join("upstream.git").display()),
        temp.path().join("upstream.git").display().to_string(),
        "git://127.0.0.1/x.git".into(),
        "ssh://git@127.0.0.1/x.git".into(),
        "http://127.0.0.1:9/x.git".into(),
    ] {
        let out = r
            .command(&repo)
            .args(["ls-remote", "--end-of-options", &url])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!out.status.success(), "{url}");
    }
    assert!(!marker.exists());
    // The URL constructor refuses anything but vetted http(s) URLs.
    let parse = |s: &str| bigit_core::net::target::parse(s);
    assert!(parse("file:///etc/passwd").is_err());
    assert!(parse("ext::sh").is_err());
    let plain = parse("http://127.0.0.1:8080/x.git").unwrap();
    assert_eq!(
        Remote::new(&plain, 8080, &[LOOPBACK], false, None).unwrap_err(),
        RemoteError::Invalid
    );
    let named = parse("https://git.example.com/x.git").unwrap();
    assert_eq!(
        Remote::new(&named, 443, &[], false, None).unwrap_err(),
        RemoteError::Invalid
    );
    let literal = parse("https://93.184.216.34/x.git").unwrap();
    assert_eq!(
        Remote::new(&literal, 443, &[LOOPBACK], false, None).unwrap_err(),
        RemoteError::Invalid,
        "a literal must be pinned to itself"
    );
    for spec in [
        "refs/heads/main",
        "+refs/heads/*:refs/tags/x",
        "--upload-pack=x:refs/x",
        "+refs/heads/a..b:refs/x",
        "+HEAD:refs/x",
    ] {
        assert!(!refspec_valid(spec), "{spec}");
    }
    assert!(refspec_valid("+refs/heads/*:refs/bigit-mirror/1/heads/*"));
}

#[test]
fn oversized_fetches_and_slow_remotes_are_killed() {
    let temp = tempfile::tempdir().unwrap();
    upstream(temp.path(), 512 * 1024);
    let server = GitHttpServer::start(temp.path().into(), Mode::Serve { auth: None });
    let repo = local(temp.path());
    let r = remote(
        &format!("http://127.0.0.1:{}/upstream.git", server.port),
        None,
    );
    let tiny = Limits {
        timeout: Duration::from_secs(60),
        max_bytes: 16 * 1024,
    };
    assert_eq!(
        r.fetch(&repo, &mirror_specs(), tiny).unwrap_err(),
        RemoteError::TooLarge
    );
    let leftovers = std::fs::read_dir(repo.join("objects/pack"))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("tmp_")
        })
        .count();
    assert_eq!(leftovers, 0);
    let hang = GitHttpServer::start(temp.path().into(), Mode::Hang);
    let r = remote(
        &format!("http://127.0.0.1:{}/upstream.git", hang.port),
        None,
    );
    let quick = Limits {
        timeout: Duration::from_secs(2),
        max_bytes: 1 << 20,
    };
    let start = Instant::now();
    assert_eq!(
        r.fetch(&repo, &mirror_specs(), quick).unwrap_err(),
        RemoteError::Timeout
    );
    assert!(start.elapsed() < Duration::from_secs(30));
}

#[test]
fn push_reports_rejected_refs_and_ref_helpers_work() {
    let temp = tempfile::tempdir().unwrap();
    let first = upstream(temp.path(), 64);
    let server = GitHttpServer::start(temp.path().into(), Mode::Serve { auth: None });
    let repo = local(temp.path());
    let r = remote(
        &format!("http://127.0.0.1:{}/upstream.git", server.port),
        None,
    );
    r.fetch(&repo, &mirror_specs(), short()).unwrap();
    // A local history that diverged from upstream main.
    let tree = git(&repo, &["rev-parse", &format!("{first}^{{tree}}")]);
    let other = git(&repo, &["commit-tree", &tree, "-m", "diverged"]);
    let next = git(&repo, &["commit-tree", &tree, "-p", &first, "-m", "next"]);
    update_refs(
        &repo,
        &[
            RefChange {
                name: "refs/heads/main".into(),
                old: bigit_core::refs::ZERO.into(),
                new: other.clone(),
            },
            RefChange {
                name: "refs/heads/feature".into(),
                old: bigit_core::refs::ZERO.into(),
                new: next.clone(),
            },
        ],
    )
    .unwrap();
    // Compare-and-swap: a stale old value changes nothing.
    assert!(matches!(
        update_refs(
            &repo,
            &[RefChange {
                name: "refs/heads/main".into(),
                old: first.clone(),
                new: next.clone(),
            }]
        ),
        Err(Error::Stale)
    ));
    assert!(is_ancestor(&repo, &first, &next).unwrap());
    assert!(!is_ancestor(&repo, &first, &other).unwrap());
    assert_eq!(count_commits(&repo, &first, &next).unwrap(), 1);
    assert!(has_commit(&repo, &next).unwrap());
    let rejected = r
        .push(&repo, &["refs/heads/*:refs/heads/*".into()], false, short())
        .unwrap();
    assert_eq!(rejected, vec!["refs/heads/main".to_owned()]);
    let upstream = temp.path().join("upstream.git");
    assert_eq!(git(&upstream, &["rev-parse", "refs/heads/feature"]), next);
    assert_eq!(git(&upstream, &["rev-parse", "refs/heads/main"]), first);
    let rejected = r
        .push(&repo, &["+refs/heads/*:refs/heads/*".into()], true, short())
        .unwrap();
    assert!(rejected.is_empty());
    assert_eq!(git(&upstream, &["rev-parse", "refs/heads/main"]), other);
    set_head(&repo, "feature").unwrap();
    assert_eq!(git(&repo, &["symbolic-ref", "HEAD"]), "refs/heads/feature");
}

#[test]
fn git_versions_are_parsed_and_gated() {
    type Case<'a> = (&'a str, Option<(u32, u32, u32)>, bool);
    let cases: &[Case<'_>] = &[
        ("git version 2.56.1\n", Some((2, 56, 1)), true),
        ("git version 2.37.0", Some((2, 37, 0)), true),
        ("git version 2.36.6", Some((2, 36, 6)), false),
        ("git version 2.34.1", Some((2, 34, 1)), false),
        ("git version 1.99.9", Some((1, 99, 9)), false),
        ("git version 3.0", Some((3, 0, 0)), true),
        ("git version 2.39.3 (Apple Git-145)", Some((2, 39, 3)), true),
        ("git version 2.45.1.windows.1", Some((2, 45, 1)), true),
        ("git version 2.37.0.rc1", Some((2, 37, 0)), true),
        ("git version 2.36.0-rc2", Some((2, 36, 0)), false),
        ("git version 2", None, false),
        ("git version ", None, false),
        ("hub version 2.40.0", None, false),
        ("", None, false),
    ];
    for (output, parsed, supported) in cases {
        assert_eq!(parse_git_version(output), *parsed, "{output:?}");
        assert_eq!(version_supported(output), *supported, "{output:?}");
    }
    // The Git these tests run against is new enough (and the check runs it once).
    assert!(git_version_supported(), "{:?}", git_version());
}

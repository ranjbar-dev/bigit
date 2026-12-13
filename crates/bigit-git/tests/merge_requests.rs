#![forbid(unsafe_code)]
//! Merge request Git operations against real bare repositories.

use bigit_git::{
    Error, compare,
    diff::{self, DiffLimits, FileStatus, LineKind},
    merge::{self, Authorized, Identity, Mergeability, RefUpdate},
    position::{DiffRefs, LinePosition, Traced, Tracer},
    repo,
    suggest::{self, FileEdits, LineEdit},
};
use std::{
    cell::Cell,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

struct Repo {
    dir: tempfile::TempDir,
    root: PathBuf,
    tick: Cell<i64>,
}

const MODE: &str = "100644";

impl Repo {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = repo::ensure_at(dir.path(), 7).unwrap();
        Self {
            dir,
            root,
            tick: Cell::new(1_700_000_000),
        }
    }

    fn git(&self) -> Command {
        repo::command(&self.root)
    }

    fn run(&self, cmd: &mut Command) -> String {
        let out = cmd.stderr(Stdio::inherit()).output().unwrap();
        assert!(out.status.success(), "{cmd:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn blob(&self, data: &[u8]) -> String {
        let mut child = self
            .git()
            .args(["hash-object", "-w", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(data).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn commit_as(
        &self,
        parents: &[&str],
        files: &[(&str, &str, &[u8])],
        message: &str,
        author: &str,
    ) -> String {
        let n = self.tick.get() + 60;
        self.tick.set(n);
        let index = self.dir.path().join(format!("index-{n}"));
        for (path, mode, data) in files {
            let blob = self.blob(data);
            self.run(
                self.git()
                    .env("GIT_INDEX_FILE", &index)
                    .args(["update-index", "--add", "--cacheinfo"])
                    .arg(format!("{mode},{blob},{path}")),
            );
        }
        let tree = if files.is_empty() {
            self.run(
                self.git()
                    .args(["hash-object", "-t", "tree", "-w", "--stdin"]),
            )
        } else {
            self.run(self.git().env("GIT_INDEX_FILE", &index).arg("write-tree"))
        };
        let mut cmd = self.git();
        cmd.env("GIT_AUTHOR_NAME", author)
            .env(
                "GIT_AUTHOR_EMAIL",
                format!("{}@example.com", author.to_lowercase()),
            )
            .env("GIT_AUTHOR_DATE", format!("@{n} +0200"))
            .env("GIT_COMMITTER_NAME", author)
            .env(
                "GIT_COMMITTER_EMAIL",
                format!("{}@example.com", author.to_lowercase()),
            )
            .env("GIT_COMMITTER_DATE", format!("@{n} +0200"))
            .args(["commit-tree", &tree, "-m", message]);
        for parent in parents {
            cmd.args(["-p", parent]);
        }
        self.run(&mut cmd)
    }

    fn commit(&self, parents: &[&str], files: &[(&str, &[u8])], message: &str) -> String {
        let files: Vec<_> = files.iter().map(|(p, d)| (*p, MODE, *d)).collect();
        self.commit_as(parents, &files, message, "Alice")
    }

    fn set(&self, branch: &str, sha: &str) {
        self.run(
            self.git()
                .args(["update-ref", &format!("refs/heads/{branch}"), sha]),
        );
    }

    fn head(&self, branch: &str) -> String {
        self.run(
            self.git()
                .args(["rev-parse", "--verify", &format!("refs/heads/{branch}")]),
        )
    }

    fn show(&self, spec: &str) -> Vec<u8> {
        let out = self.git().args(["cat-file", "-p", spec]).output().unwrap();
        assert!(out.status.success(), "{spec}");
        out.stdout
    }

    fn parents(&self, sha: &str) -> Vec<String> {
        self.run(self.git().args(["rev-list", "--parents", "-n1", sha]))
            .split(' ')
            .skip(1)
            .map(str::to_owned)
            .collect()
    }

    fn format(&self, sha: &str, format: &str) -> String {
        self.run(
            self.git()
                .args(["log", "-1", &format!("--format={format}"), sha]),
        )
    }

    fn apply(&self, update: &RefUpdate) -> Result<(), Error> {
        merge::update_ref(&self.root, &Authorized::by_caller(1, update))
    }
}

fn numbered(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

fn me() -> Identity {
    Identity {
        name: "Merger".into(),
        email: "merger@example.com".into(),
        time: 1_800_000_000,
        offset_minutes: 60,
    }
}

#[test]
fn compare_merge_base_commits_and_counts() {
    let r = Repo::new();
    let base = r.commit(&[], &[("a", b"1\n")], "base");
    let mut head = base.clone();
    for i in 0..5 {
        head = r.commit(
            &[&head],
            &[("a", format!("{i}\n").as_bytes())],
            &format!("change {i}\n\nbody {i}\nmore"),
        );
    }
    let target = r.commit(&[&base], &[("b", b"x\n")], "target");
    assert_eq!(
        compare::merge_base(&r.root, &target, &head).unwrap(),
        Some(base.clone())
    );
    let other = r.commit(&[], &[("z", b"z\n")], "root");
    assert_eq!(compare::merge_base(&r.root, &other, &head).unwrap(), None);
    assert!(compare::is_ancestor(&r.root, &base, &head).unwrap());
    assert!(!compare::is_ancestor(&r.root, &target, &head).unwrap());
    assert_eq!(
        compare::ahead_behind(&r.root, &target, &head).unwrap(),
        compare::AheadBehind {
            ahead: 5,
            behind: 1
        }
    );
    assert_eq!(compare::count(&r.root, &base, &head, 100).unwrap(), 5);
    assert_eq!(compare::count(&r.root, &base, &head, 3).unwrap(), 3);

    let page = compare::commits(&r.root, Some(&base), &head, 0, 2).unwrap();
    assert_eq!(page.commits.len(), 2);
    assert_eq!(page.next_skip, Some(2));
    let newest = &page.commits[0];
    assert_eq!(newest.id, head);
    assert_eq!(newest.title, "change 4");
    assert_eq!(newest.body, "body 4\nmore");
    assert_eq!(newest.author_email, "alice@example.com");
    assert_eq!(newest.parent_ids.len(), 1);
    assert!(newest.authored_at.ends_with('Z'));
    let last = compare::commits(&r.root, Some(&base), &head, 4, 2).unwrap();
    assert_eq!(last.commits.len(), 1);
    assert_eq!(last.next_skip, None);
    assert_eq!(last.commits[0].title, "change 0");
    assert!(matches!(
        compare::commits(&r.root, Some(&base), &head, 0, 101),
        Err(Error::Invalid)
    ));
}

#[test]
fn diff_covers_file_kinds_and_positions() {
    let r = Repo::new();
    let lf = numbered(30);
    let base = r.commit_as(
        &[],
        &[
            ("keep.txt", MODE, lf.as_bytes()),
            ("gone.txt", MODE, b"bye\n"),
            ("old name.txt", MODE, numbered(20).as_bytes()),
            ("bin.dat", MODE, b"\0\x01\x02"),
            ("script.sh", MODE, b"#!/bin/sh\n"),
            ("crlf.txt", MODE, b"one\r\ntwo\r\n"),
            ("tail.txt", MODE, b"x\ny"),
        ],
        "base",
        "Alice",
    );
    let changed = lf.replace("line 15\n", "line fifteen\n");
    let head = r.commit_as(
        &[&base],
        &[
            ("keep.txt", MODE, changed.as_bytes()),
            ("new name.txt", MODE, numbered(20).as_bytes()),
            ("bin.dat", MODE, b"\0\x01\x03"),
            ("script.sh", "100755", b"#!/bin/sh\n"),
            ("crlf.txt", MODE, b"one\ntwo\r\n"),
            ("tail.txt", MODE, b"x\ny\n"),
            ("empty", MODE, b""),
            ("ünï/cödé.rs", MODE, b"fn main() {}\n"),
        ],
        "head",
        "Alice",
    );
    let d = diff::diff(&r.root, &base, &head, &DiffLimits::default()).unwrap();
    assert!(!d.overflow);
    let file = |p: &str| {
        d.files
            .iter()
            .find(|f| f.stat.new_path == p)
            .unwrap_or_else(|| panic!("{p}"))
    };

    let keep = file("keep.txt");
    assert_eq!(keep.stat.status, FileStatus::Modified);
    assert_eq!((keep.stat.additions, keep.stat.deletions), (1, 1));
    assert_eq!(keep.hunks.len(), 1);
    assert_eq!(keep.hunks[0].header, "@@ -12,7 +12,7 @@");
    let removed = keep.hunks[0]
        .lines
        .iter()
        .find(|l| l.kind == LineKind::Removed)
        .unwrap();
    assert_eq!((removed.old_line, removed.new_line), (Some(15), None));
    assert_eq!(removed.text, "line 15");
    assert_eq!(removed.line_code, diff::line_code("keep.txt", 15, 15));
    let added = keep.hunks[0]
        .lines
        .iter()
        .find(|l| l.kind == LineKind::Added)
        .unwrap();
    assert_eq!(added.line_code, diff::line_code("keep.txt", 16, 15));
    assert_eq!(keep.stat.file_hash, diff::file_hash("keep.txt"));

    let gone = file("gone.txt");
    assert_eq!(gone.stat.status, FileStatus::Deleted);
    assert_eq!(gone.stat.new_mode, "000000");
    assert_eq!(gone.hunks[0].header, "@@ -1 +0,0 @@");

    let renamed = file("new name.txt");
    assert_eq!(renamed.stat.status, FileStatus::Renamed);
    assert_eq!(renamed.stat.old_path, "old name.txt");
    assert_eq!(renamed.stat.similarity, Some(100));
    assert!(renamed.hunks.is_empty());

    let bin = file("bin.dat");
    assert!(bin.stat.binary && bin.hunks.is_empty());

    let script = file("script.sh");
    assert_eq!(
        (script.stat.old_mode.as_str(), script.stat.new_mode.as_str()),
        ("100644", "100755")
    );
    assert!(script.hunks.is_empty());

    let crlf = file("crlf.txt");
    let texts: Vec<_> = crlf.hunks[0]
        .lines
        .iter()
        .map(|l| (l.kind, l.text.as_str()))
        .collect();
    assert_eq!(
        texts,
        [
            (LineKind::Removed, "one\r"),
            (LineKind::Added, "one"),
            (LineKind::Context, "two\r")
        ]
    );

    let tail = file("tail.txt");
    let last_removed = tail.hunks[0]
        .lines
        .iter()
        .find(|l| l.kind == LineKind::Removed)
        .unwrap();
    assert!(last_removed.no_newline && last_removed.text == "y");

    let empty = file("empty");
    assert_eq!(empty.stat.status, FileStatus::Added);
    assert!(empty.hunks.is_empty() && !empty.stat.binary);

    let unicode = file("ünï/cödé.rs");
    assert_eq!(unicode.hunks[0].header, "@@ -0,0 +1 @@");
    assert_eq!(unicode.stat.file_hash, diff::file_hash("ünï/cödé.rs"));

    // Stable across requests, and equal to the cheap stats.
    let again = diff::diff(&r.root, &base, &head, &DiffLimits::default()).unwrap();
    assert_eq!(again, d);
    let stats = diff::diff_stats(&r.root, &base, &head, 1000).unwrap();
    assert_eq!(stats.total_files, d.total_files);
    assert_eq!(stats.files.len(), d.files.len());
    assert_eq!(
        (stats.additions, stats.deletions),
        (d.additions, d.deletions)
    );

    let patch = diff::raw_patch(&r.root, &base, &head, &["keep.txt"], 1 << 20).unwrap();
    let patch = String::from_utf8(patch).unwrap();
    assert!(patch.contains("-line 15\n+line fifteen\n"));
    assert!(matches!(
        diff::raw_patch(&r.root, &base, &head, &[], 10),
        Err(Error::Limit)
    ));
}

#[test]
fn diff_limits_collapse_instead_of_failing() {
    let r = Repo::new();
    let base = r.commit(&[], &[("big", b"0\n"), ("small", b"a\n")], "base");
    let files: Vec<(String, Vec<u8>)> = (0..5)
        .map(|i| (format!("f{i}"), format!("{i}\n").into_bytes()))
        .chain([
            ("big".to_owned(), numbered(300).into_bytes()),
            ("small".to_owned(), b"b\n".to_vec()),
        ])
        .collect();
    let refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(p, d)| (p.as_str(), d.as_slice()))
        .collect();
    let head = r.commit(&[&base], &refs, "head");

    let few = DiffLimits {
        max_files: 3,
        ..DiffLimits::default()
    };
    let d = diff::diff(&r.root, &base, &head, &few).unwrap();
    assert_eq!((d.files.len(), d.total_files, d.overflow), (3, 7, true));

    let small_files = DiffLimits {
        max_file_lines: 100,
        ..DiffLimits::default()
    };
    let d = diff::diff(&r.root, &base, &head, &small_files).unwrap();
    let big = d.files.iter().find(|f| f.stat.new_path == "big").unwrap();
    assert!(big.collapsed && big.hunks.is_empty() && !big.too_large);
    assert_eq!(big.stat.additions, 300);
    let small = d.files.iter().find(|f| f.stat.new_path == "small").unwrap();
    assert!(!small.collapsed && !small.hunks.is_empty());
    let expanded = diff::file_diff(&r.root, &base, &head, "big", "big", &small_files).unwrap();
    assert!(!expanded.collapsed && expanded.hunks[0].lines.len() == 301);

    let tiny_blobs = DiffLimits {
        max_blob_bytes: 100,
        ..DiffLimits::default()
    };
    let d = diff::diff(&r.root, &base, &head, &tiny_blobs).unwrap();
    let big = d.files.iter().find(|f| f.stat.new_path == "big").unwrap();
    assert!(big.too_large && big.hunks.is_empty());

    let budget = DiffLimits {
        max_lines: 10,
        ..DiffLimits::default()
    };
    let d = diff::diff(&r.root, &base, &head, &budget).unwrap();
    let rendered: usize = d
        .files
        .iter()
        .flat_map(|f| &f.hunks)
        .map(|h| h.lines.len())
        .sum();
    assert!(rendered <= 10);
    assert!(d.files.iter().any(|f| f.collapsed));
    assert!(matches!(
        diff::file_diff(&r.root, &base, &head, "nope", "nope", &budget),
        Err(Error::NotFound)
    ));
}

#[test]
fn positions_follow_new_versions() {
    let r = Repo::new();
    let text = numbered(30);
    let a = r.commit(&[], &[("f.txt", text.as_bytes())], "base");
    let v1 = text.replace("line 15\n", "line fifteen\n");
    let b = r.commit(&[&a], &[("f.txt", v1.as_bytes())], "v1");
    let old = DiffRefs {
        base_sha: a.clone(),
        head_sha: b.clone(),
    };
    let pos = |old_line, new_line| LinePosition {
        old_path: "f.txt".into(),
        new_path: "f.txt".into(),
        old_line,
        new_line,
    };

    // Two lines inserted at the top shift everything by two.
    let v2 = format!("top 1\ntop 2\n{v1}");
    let d = r.commit(&[&b], &[("f.txt", v2.as_bytes())], "v2");
    let new = DiffRefs {
        base_sha: a.clone(),
        head_sha: d.clone(),
    };
    let mut tracer = Tracer::new(&r.root, old.clone(), new.clone()).unwrap();
    assert_eq!(
        tracer.trace(&pos(None, Some(15))).unwrap(),
        Traced::Current(pos(None, Some(17)))
    );
    assert_eq!(
        tracer.trace(&pos(Some(15), None)).unwrap(),
        Traced::Current(pos(Some(15), None))
    );
    assert_eq!(
        tracer.trace(&pos(Some(13), Some(13))).unwrap(),
        Traced::Current(pos(Some(13), Some(15)))
    );
    // Unchanged lines far from any change are no longer shown.
    assert_eq!(
        tracer.trace(&pos(Some(25), Some(25))).unwrap(),
        Traced::Outdated
    );

    // Same refs: unchanged.
    let mut same = Tracer::new(&r.root, old.clone(), old.clone()).unwrap();
    assert_eq!(
        same.trace(&pos(None, Some(15))).unwrap(),
        Traced::Current(pos(None, Some(15)))
    );

    // The commented line is rewritten: outdated.
    let v3 = text.replace("line 15\n", "line FIFTEEN\n");
    let d3 = r.commit(&[&b], &[("f.txt", v3.as_bytes())], "v3");
    let mut tracer = Tracer::new(
        &r.root,
        old.clone(),
        DiffRefs {
            base_sha: a.clone(),
            head_sha: d3,
        },
    )
    .unwrap();
    assert_eq!(
        tracer.trace(&pos(None, Some(15))).unwrap(),
        Traced::Outdated
    );

    // Renamed file with a shifted line.
    let d4 = r.commit(&[&b], &[("g.txt", v2.as_bytes())], "rename");
    let mut tracer = Tracer::new(
        &r.root,
        old.clone(),
        DiffRefs {
            base_sha: a.clone(),
            head_sha: d4,
        },
    )
    .unwrap();
    assert_eq!(
        tracer.trace(&pos(None, Some(15))).unwrap(),
        Traced::Current(LinePosition {
            old_path: "f.txt".into(),
            new_path: "g.txt".into(),
            old_line: None,
            new_line: Some(17),
        })
    );

    // The target picked up the same change: the added line is now unchanged
    // and no longer part of the diff.
    let c = r.commit(&[&a], &[("f.txt", v1.as_bytes())], "target");
    let mut tracer = Tracer::new(
        &r.root,
        old,
        DiffRefs {
            base_sha: c,
            head_sha: b,
        },
    )
    .unwrap();
    assert_eq!(
        tracer.trace(&pos(None, Some(15))).unwrap(),
        Traced::Outdated
    );
    assert!(matches!(
        tracer.trace(&LinePosition {
            old_path: "../f".into(),
            ..pos(None, Some(1))
        }),
        Err(Error::Invalid)
    ));
}

/// main: base -> t1 (edits b); feature: base -> s1 (edits a) -> s2.
fn branches(r: &Repo) -> (String, String, String) {
    let base = r.commit(&[], &[("a", b"a\n"), ("b", b"b\n")], "base");
    let t1 = r.commit(&[&base], &[("a", b"a\n"), ("b", b"B\n")], "t1");
    let s1 = r.commit_as(
        &[&base],
        &[("a", MODE, b"A\n"), ("b", MODE, b"b\n")],
        "s1",
        "Bob",
    );
    let s2 = r.commit_as(
        &[&s1],
        &[
            ("a", MODE, b"A\n"),
            ("b", MODE, b"b\n"),
            ("c", MODE, b"c\n"),
        ],
        "s2\n\nbody",
        "Carol",
    );
    r.set("main", &t1);
    r.set("feature", &s2);
    (base, t1, s2)
}

#[test]
fn mergeability_reports_every_state() {
    let r = Repo::new();
    let (base, t1, s2) = branches(&r);
    match merge::mergeability(&r.root, &t1, &s2).unwrap() {
        Mergeability::Clean {
            merge_base,
            fast_forward,
            ..
        } => {
            assert_eq!(merge_base, base);
            assert!(!fast_forward);
        }
        other => panic!("{other:?}"),
    }
    let m = merge::mergeability(&r.root, &base, &s2).unwrap();
    assert!(m.can_be_merged() && !m.needs_rebase());
    assert_eq!(
        merge::mergeability(&r.root, &s2, &base).unwrap(),
        Mergeability::AlreadyMerged
    );
    let conflict = r.commit(&[&base], &[("a", b"other\n"), ("b", b"B\n")], "c");
    match merge::mergeability(&r.root, &conflict, &s2).unwrap() {
        Mergeability::Conflicted { paths, merge_base } => {
            assert_eq!(paths, ["a"]);
            assert_eq!(merge_base, base);
        }
        other => panic!("{other:?}"),
    }
    let unrelated = r.commit(&[], &[("z", b"z\n")], "z");
    assert!(matches!(
        merge::mergeability(&r.root, &unrelated, &s2),
        Err(Error::Unrelated)
    ));
    // Nothing moved.
    assert_eq!(r.head("main"), t1);
    assert_eq!(r.head("feature"), s2);
}

#[test]
fn merge_commit_squash_and_fast_forward() {
    let r = Repo::new();
    let (base, t1, s2) = branches(&r);
    let author = Identity {
        name: "Bob".into(),
        email: "bob@example.com".into(),
        time: 1_750_000_000,
        offset_minutes: -300,
    };

    let update = merge::prepare_merge(
        &r.root,
        "main",
        &t1,
        &s2,
        "Merge branch 'feature' into 'main'",
        &me(),
        &me(),
    )
    .unwrap();
    assert_eq!(r.head("main"), t1, "prepare must not move the ref");
    assert_eq!(update.ref_name, "refs/heads/main");
    assert_eq!(update.old_sha, t1);
    r.apply(&update).unwrap();
    let merged = r.head("main");
    assert_eq!(r.parents(&merged), [t1.clone(), s2.clone()]);
    assert_eq!(r.show(&format!("{merged}:a")), b"A\n");
    assert_eq!(r.show(&format!("{merged}:b")), b"B\n");
    assert_eq!(
        r.format(&merged, "%an|%ae|%cn|%s|%ad"),
        "Merger|merger@example.com|Merger|Merge branch 'feature' into 'main'|Fri Jan 15 09:00:00 2027 +0100"
    );
    // Applying the same update again: the branch moved.
    assert!(matches!(r.apply(&update), Err(Error::Stale)));
    assert!(matches!(
        merge::prepare_merge(&r.root, "main", &merged, &s2, "again", &me(), &me()),
        Err(Error::AlreadyMerged)
    ));

    // Squash onto a fresh target.
    r.set("main", &t1);
    let update = merge::prepare_squash(
        &r.root,
        "main",
        &t1,
        &s2,
        "Feature\n\nsquashed",
        &author,
        &me(),
    )
    .unwrap();
    r.apply(&update).unwrap();
    let squashed = r.head("main");
    assert_eq!(r.parents(&squashed), std::slice::from_ref(&t1));
    assert_eq!(r.show(&format!("{squashed}:c")), b"c\n");
    assert_eq!(
        r.format(&squashed, "%an|%ae|%cn|%ce|%B"),
        "Bob|bob@example.com|Merger|merger@example.com|Feature\n\nsquashed"
    );

    // Fast-forward needs a rebased source.
    r.set("main", &t1);
    assert!(matches!(
        merge::prepare_fast_forward(&r.root, "main", &t1, &s2),
        Err(Error::NotFastForward)
    ));
    r.set("main", &base);
    let update = merge::prepare_fast_forward(&r.root, "main", &base, &s2).unwrap();
    assert_eq!(update.new_sha, s2);
    r.apply(&update).unwrap();
    assert_eq!(r.head("main"), s2);

    // CAS: the target moved between reading and preparing.
    r.set("main", &t1);
    assert!(matches!(
        merge::prepare_merge(&r.root, "main", &base, &s2, "m", &me(), &me()),
        Err(Error::Stale)
    ));
    // CAS: the target moved between preparing and applying.
    let update = merge::prepare_squash(&r.root, "main", &t1, &s2, "m", &me(), &me()).unwrap();
    let racing = r.commit(&[&t1], &[("a", b"a\n"), ("b", b"race\n")], "race");
    r.set("main", &racing);
    assert!(matches!(r.apply(&update), Err(Error::Stale)));
    assert_eq!(r.head("main"), racing);

    // Conflicts never touch the ref.
    let conflict = r.commit(&[&base], &[("a", b"other\n"), ("b", b"b\n")], "c");
    r.set("main", &conflict);
    match merge::prepare_merge(&r.root, "main", &conflict, &s2, "m", &me(), &me()) {
        Err(Error::Conflict { paths }) => assert_eq!(paths, ["a"]),
        other => panic!("{other:?}"),
    }
    assert_eq!(r.head("main"), conflict);
}

#[test]
fn rebase_replays_commits_and_fails_cleanly() {
    let r = Repo::new();
    let (base, t1, s2) = branches(&r);
    let update = merge::rebase(&r.root, "feature", &s2, &t1, &me())
        .unwrap()
        .unwrap();
    assert_eq!(r.head("feature"), s2, "rebase must not move the ref");
    r.apply(&update).unwrap();
    let new_head = r.head("feature");
    let page = compare::commits(&r.root, Some(&t1), &new_head, 0, 10).unwrap();
    let titles: Vec<_> = page.commits.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, ["s2", "s1"]);
    assert_eq!(page.commits[1].parent_ids, std::slice::from_ref(&t1));
    assert_eq!(page.commits[0].body, "body");
    assert_eq!(page.commits[0].author_name, "Carol");
    assert_eq!(page.commits[1].author_name, "Bob");
    assert!(page.commits.iter().all(|c| c.committer_name == "Merger"));
    assert_eq!(r.show(&format!("{new_head}:b")), b"B\n");
    assert!(matches!(
        merge::mergeability(&r.root, &t1, &new_head).unwrap(),
        Mergeability::Clean {
            fast_forward: true,
            ..
        }
    ));
    // Already up to date.
    assert_eq!(
        merge::rebase(&r.root, "feature", &new_head, &t1, &me()).unwrap(),
        None
    );

    // A conflicting target: error, refs untouched.
    let conflict = r.commit(&[&base], &[("a", b"other\n"), ("b", b"b\n")], "c");
    r.set("main", &conflict);
    r.set("feature", &s2);
    match merge::rebase(&r.root, "feature", &s2, &conflict, &me()) {
        Err(Error::Conflict { paths }) => assert_eq!(paths, ["a"]),
        other => panic!("{other:?}"),
    }
    assert_eq!(r.head("feature"), s2);
    assert_eq!(r.head("main"), conflict);
    // Stale source.
    assert!(matches!(
        merge::rebase(&r.root, "feature", &base, &t1, &me()),
        Err(Error::Stale)
    ));
}

#[test]
fn suggestions_apply_as_one_commit() {
    let r = Repo::new();
    let base = r.commit_as(
        &[],
        &[
            ("src/lib.rs", MODE, numbered(10).as_bytes()),
            ("run.sh", "100755", b"echo one\r\necho two\r\n"),
        ],
        "base",
        "Alice",
    );
    r.set("feature", &base);
    let edit = |from, to, expected: &[&str], replacement: &[&str]| LineEdit {
        from_line: from,
        to_line: to,
        expected: expected.iter().map(|s| s.to_string()).collect(),
        replacement: replacement.iter().map(|s| s.to_string()).collect(),
    };
    let single = [FileEdits {
        path: "src/lib.rs".into(),
        edits: vec![edit(2, 2, &["line 2"], &["line two"])],
    }];
    let update = suggest::apply_suggestions(
        &r.root,
        "feature",
        &base,
        &single,
        "Apply suggestion",
        &me(),
        &me(),
    )
    .unwrap();
    r.apply(&update).unwrap();
    let one = r.head("feature");
    assert_eq!(r.parents(&one), std::slice::from_ref(&base));
    let content = String::from_utf8(r.show(&format!("{one}:src/lib.rs"))).unwrap();
    assert_eq!(content, numbered(10).replace("line 2\n", "line two\n"));

    // Batch across files with multi-line ranges and CRLF.
    let batch = [
        FileEdits {
            path: "src/lib.rs".into(),
            edits: vec![
                edit(4, 6, &["line 4", "line 5", "line 6"], &["four to six"]),
                edit(9, 10, &["line 9", "line 10"], &[]),
            ],
        },
        FileEdits {
            path: "run.sh".into(),
            edits: vec![edit(2, 2, &["echo two"], &["echo 2", "echo 3"])],
        },
    ];
    let update = suggest::apply_suggestions(
        &r.root,
        "feature",
        &one,
        &batch,
        "Apply 3 suggestions",
        &me(),
        &me(),
    )
    .unwrap();
    r.apply(&update).unwrap();
    let two = r.head("feature");
    assert_eq!(
        String::from_utf8(r.show(&format!("{two}:src/lib.rs"))).unwrap(),
        "line 1\nline two\nline 3\nfour to six\nline 7\nline 8\n"
    );
    assert_eq!(
        r.show(&format!("{two}:run.sh")),
        b"echo one\r\necho 2\r\necho 3\r\n"
    );
    let mode = r.run(r.git().args(["ls-tree", &two, "run.sh"]));
    assert!(mode.starts_with("100755 "), "{mode}");

    // Stale content is rejected and nothing moves.
    assert!(matches!(
        suggest::apply_suggestions(&r.root, "feature", &two, &single, "x", &me(), &me()),
        Err(Error::Outdated)
    ));
    // Stale head is rejected.
    assert!(matches!(
        suggest::apply_suggestions(&r.root, "feature", &one, &single, "x", &me(), &me()),
        Err(Error::Stale)
    ));
    assert_eq!(r.head("feature"), two);
}

#[test]
fn hostile_inputs_are_rejected_before_any_process() {
    // A root that does not exist: any spawned process or opened repository
    // would fail with Storage, NotFound or Io instead of Invalid.
    let root = Path::new("/nonexistent/bigit-hostile");
    let ok = "0123456789abcdef0123456789abcdef01234567";
    let invalid = |e: Result<(), Error>| assert!(matches!(e, Err(Error::Invalid)), "{e:?}");
    for bad in [
        "--output=/tmp/x",
        "-n",
        "HEAD",
        "0123456789ABCDEF0123456789ABCDEF01234567",
        "0123456789abcdef",
        "0123456789abcdef0123456789abcdef0123456\n",
        "0123456789abcdef0123456789abcdef0123456g",
    ] {
        invalid(compare::merge_base(root, bad, ok).map(drop));
        invalid(compare::commits(root, Some(ok), bad, 0, 10).map(drop));
        invalid(diff::diff(root, ok, bad, &DiffLimits::default()).map(drop));
        invalid(merge::mergeability(root, bad, ok).map(drop));
        invalid(merge::prepare_fast_forward(root, "main", bad, ok).map(drop));
        invalid(merge::rebase(root, "feature", ok, bad, &me()).map(drop));
    }
    for name in [
        "-f",
        "--delete",
        "a..b",
        "main\n",
        "HEAD",
        "a b",
        "refs/../x",
    ] {
        invalid(merge::prepare_fast_forward(root, name, ok, ok).map(drop));
        invalid(merge::prepare_merge(root, name, ok, ok, "m", &me(), &me()).map(drop));
        invalid(merge::rebase(root, name, ok, ok, &me()).map(drop));
    }
    for path in [
        "../etc/passwd",
        "a/../../b",
        "a\nb",
        "/abs",
        ".git/config",
        "",
    ] {
        invalid(diff::file_diff(root, ok, ok, path, path, &DiffLimits::default()).map(drop));
        invalid(diff::raw_patch(root, ok, ok, &[path], 10).map(drop));
        let files = [FileEdits {
            path: path.into(),
            edits: vec![LineEdit {
                from_line: 1,
                to_line: 1,
                expected: vec!["a".into()],
                replacement: vec![],
            }],
        }];
        invalid(suggest::apply_suggestions(root, "main", ok, &files, "m", &me(), &me()).map(drop));
    }
    let mut bad_identity = me();
    bad_identity.name = "Eve <evil@example.com>\nInjected".into();
    invalid(merge::prepare_merge(root, "main", ok, ok, "m", &bad_identity, &me()).map(drop));
    invalid(merge::prepare_merge(root, "main", ok, ok, "  \n", &me(), &me()).map(drop));
    for update in [
        RefUpdate {
            ref_name: "refs/tags/v1".into(),
            old_sha: ok.into(),
            new_sha: "1".repeat(40),
        },
        RefUpdate {
            ref_name: "refs/heads/-x".into(),
            old_sha: ok.into(),
            new_sha: "1".repeat(40),
        },
        RefUpdate {
            ref_name: "refs/heads/main".into(),
            old_sha: ok.into(),
            new_sha: "0".repeat(40),
        },
    ] {
        invalid(merge::update_ref(root, &Authorized::by_caller(1, &update)));
    }
}

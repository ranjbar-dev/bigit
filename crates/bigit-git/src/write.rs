//! Commits made from file actions without a working tree: the web editor and the
//! commits API (`create`, `update`, `delete`, `move`, `chmod`), wiki pages and snippet
//! files.
//!
//! [`commit`] only writes objects and returns a [`RefUpdate`]; nothing is reachable until
//! the caller moves the branch with [`crate::merge::update_ref`] (a compare-and-swap)
//! after authorizing the update exactly like a push (see the `merge` module docs).
//!
//! Every path is checked with the tree path validator before it reaches the tree editor.
//! Within one commit a path may be touched by one action only, and no touched path may
//! be a directory prefix of another, so each action is checked against the base tree
//! alone and the result does not depend on action order. Blocking: run inside
//! `spawn_blocking`.
use crate::{
    error::{Error, Result},
    exec,
    merge::{self, Identity, RefUpdate},
};
use gix::{ObjectId, objs::tree::EntryKind};
use std::path::Path;

/// Most actions in one commit.
pub const MAX_ACTIONS: usize = 100;
/// Largest single file written through an action.
pub const MAX_FILE: usize = 10 * 1024 * 1024;

/// One change to the tree. Paths are relative to the repository root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// A new file; fails with [`Error::Exists`] when the path exists.
    Create {
        path: String,
        content: Vec<u8>,
        executable: bool,
    },
    /// Replace the content of an existing regular file, keeping its mode.
    /// `last_commit_id`: the newest commit touching the file the editor saw; a newer one
    /// fails with [`Error::Stale`].
    Update {
        path: String,
        content: Vec<u8>,
        last_commit_id: Option<String>,
    },
    Delete {
        path: String,
        last_commit_id: Option<String>,
    },
    /// Rename `from` to `to` (which must not exist), optionally with new content.
    Move {
        from: String,
        to: String,
        content: Option<Vec<u8>>,
        last_commit_id: Option<String>,
    },
    Chmod {
        path: String,
        executable: bool,
    },
}

impl Action {
    fn paths(&self) -> Vec<&str> {
        match self {
            Self::Create { path, .. }
            | Self::Update { path, .. }
            | Self::Delete { path, .. }
            | Self::Chmod { path, .. } => vec![path],
            Self::Move { from, to, .. } => vec![from, to],
        }
    }
}

/// Where the new commit goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Base {
    /// The branch exists and must still point at `head`.
    Branch { head: String },
    /// The branch does not exist yet. The commit's parent is `start` (another branch's
    /// head), or none for the first commit of an empty repository.
    NewBranch { start: Option<String> },
}

/// The newest commit reachable from `head` that touched `path`, if any.
pub fn last_commit_for_path(root: &Path, head: &str, path: &str) -> Result<Option<String>> {
    let head = exec::oid(head)?;
    if !exec::path_valid(path) {
        return Err(Error::Invalid);
    }
    let (status, out) = exec::output(
        exec::git(root)
            .args(["rev-list", "--max-count=1"])
            .arg(head.to_string())
            .args(["--", path]),
        64,
    )?;
    if !status.success() {
        return Err(Error::NotFound);
    }
    let text = std::str::from_utf8(&out)
        .map_err(|_| Error::Storage)?
        .trim();
    if text.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        exec::oid(text).map_err(|_| Error::Storage)?.to_string(),
    ))
}

/// The commit branch `branch` points at, or `None` when it does not exist.
pub fn branch_head(root: &Path, branch: &str) -> Result<Option<String>> {
    let reference = exec::branch(branch)?;
    let repo = gix::open(root).map_err(|_| Error::Storage)?;
    Ok(merge::head(&repo, &reference)?.map(|id| id.to_string()))
}

/// Whether the repository has no branch at all (a first commit may start one).
pub fn no_branches(root: &Path) -> Result<bool> {
    let repo = gix::open(root).map_err(|_| Error::Storage)?;
    let refs = repo.references().map_err(|_| Error::Storage)?;
    let mut heads = refs.prefixed("refs/heads/").map_err(|_| Error::Storage)?;
    Ok(heads.next().is_none())
}

/// One entry of a pushed tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeFile {
    pub path: String,
    /// `blob`, `tree` (never listed: trees are walked) or `commit` (a submodule).
    pub kind: String,
    /// Octal mode as Git prints it (`100644`, `100755`, `120000`, …).
    pub mode: String,
    /// Blob size in bytes (0 for submodules).
    pub size: u64,
}

/// Every file of `commit`'s tree (recursively), at most `max` entries; more is
/// [`Error::Limit`]. With `quarantine`, objects of a push still in its quarantine
/// directory are visible. Paths that are not valid UTF-8 or not valid tree paths are
/// [`Error::Invalid`].
pub fn tree_files(
    root: &Path,
    quarantine: Option<&Path>,
    commit: &str,
    max: usize,
) -> Result<Vec<TreeFile>> {
    let id = exec::oid(commit)?;
    let mut cmd = exec::git(root);
    if let Some(dir) = quarantine {
        cmd.env("GIT_OBJECT_DIRECTORY", dir)
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", root.join("objects"));
    }
    cmd.args(["ls-tree", "-r", "-l", "-z", "--full-tree"])
        .arg(format!("{id}^{{tree}}"));
    // One entry is at most ~4.2 KiB (mode, type, id, size, 4096-byte path).
    let (status, out) = exec::output(&mut cmd, max.saturating_mul(4200).max(4200))?;
    if !status.success() {
        return Err(Error::NotFound);
    }
    let mut files = Vec::new();
    for record in out.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        if files.len() >= max {
            return Err(Error::Limit);
        }
        let text = std::str::from_utf8(record).map_err(|_| Error::Invalid)?;
        let (meta, path) = text.split_once('\t').ok_or(Error::Storage)?;
        let mut fields = meta.split_whitespace();
        let (Some(mode), Some(kind), Some(_), Some(size)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err(Error::Storage);
        };
        if !exec::path_valid(path) {
            return Err(Error::Invalid);
        }
        files.push(TreeFile {
            path: path.to_owned(),
            kind: kind.to_owned(),
            mode: mode.to_owned(),
            size: size.parse().unwrap_or(0),
        });
    }
    Ok(files)
}

fn overlaps(a: &str, b: &str) -> bool {
    a == b
        || (a.len() > b.len() && a.starts_with(b) && a.as_bytes()[b.len()] == b'/')
        || (b.len() > a.len() && b.starts_with(a) && b.as_bytes()[a.len()] == b'/')
}

fn validate(actions: &[Action]) -> Result<()> {
    if actions.is_empty() || actions.len() > MAX_ACTIONS {
        return Err(Error::Invalid);
    }
    let mut seen: Vec<&str> = Vec::with_capacity(actions.len() + 1);
    for action in actions {
        let content = match action {
            Action::Create { content, .. } | Action::Update { content, .. } => Some(content),
            Action::Move { content, .. } => content.as_ref(),
            _ => None,
        };
        if content.is_some_and(|c| c.len() > MAX_FILE) {
            return Err(Error::Limit);
        }
        for path in action.paths() {
            if !exec::path_valid(path) || seen.iter().any(|p| overlaps(p, path)) {
                return Err(Error::Invalid);
            }
            seen.push(path);
        }
    }
    Ok(())
}

/// The base tree entry at `path`: `Some((kind, id))` for any entry, `None` when absent.
/// A file on the way to `path` (`a` for `a/b`) is a conflict.
fn entry(tree: &gix::Tree<'_>, path: &str) -> Result<Option<(EntryKind, ObjectId)>> {
    let mut prefix = String::with_capacity(path.len());
    let parts: Vec<&str> = path.split('/').collect();
    for part in &parts[..parts.len() - 1] {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        match tree
            .lookup_entry_by_path(prefix.as_str())
            .map_err(|_| Error::Storage)?
        {
            Some(e) if e.mode().kind() != EntryKind::Tree => return Err(Error::Exists),
            Some(_) => {}
            None => return Ok(None),
        }
    }
    Ok(tree
        .lookup_entry_by_path(path)
        .map_err(|_| Error::Storage)?
        .map(|e| (e.mode().kind(), e.object_id())))
}

fn regular(found: Option<(EntryKind, ObjectId)>) -> Result<(EntryKind, ObjectId)> {
    match found {
        Some((kind @ (EntryKind::Blob | EntryKind::BlobExecutable), id)) => Ok((kind, id)),
        Some(_) => Err(Error::Invalid),
        None => Err(Error::NotFound),
    }
}

fn mode(executable: bool) -> EntryKind {
    if executable {
        EntryKind::BlobExecutable
    } else {
        EntryKind::Blob
    }
}

/// Writes one commit applying `actions` on top of `base` for `branch`.
pub fn commit(
    root: &Path,
    branch: &str,
    base: &Base,
    actions: &[Action],
    message_text: &str,
    author: &Identity,
    committer: &Identity,
) -> Result<RefUpdate> {
    let reference = exec::branch(branch)?;
    let message = merge::message(message_text)?;
    let (author, committer) = (author.signature()?, committer.signature()?);
    validate(actions)?;
    let repo = gix::open(root).map_err(|_| Error::Storage)?;
    let (old, parent) = match base {
        Base::Branch { head } => {
            let head = exec::oid(head)?;
            merge::expect(&repo, &reference, head)?;
            (head.to_string(), Some(head))
        }
        Base::NewBranch { start } => {
            if merge::head(&repo, &reference)?.is_some() {
                return Err(Error::Exists);
            }
            let start = start.as_deref().map(exec::oid).transpose()?;
            (bigit_core::refs::ZERO.to_owned(), start)
        }
    };
    let base_tree = match parent {
        Some(id) => repo
            .find_commit(id)
            .map_err(|_| Error::NotFound)?
            .tree_id()
            .map_err(|_| Error::Storage)?
            .detach(),
        None => ObjectId::empty_tree(repo.object_hash()),
    };
    let tree = repo.find_tree(base_tree).map_err(|_| Error::Storage)?;
    let mut editor = repo.edit_tree(base_tree).map_err(|_| Error::Storage)?;
    let blob = |content: &[u8]| -> Result<ObjectId> {
        Ok(repo
            .write_blob(content)
            .map_err(|_| Error::Storage)?
            .detach())
    };
    let check_last = |path: &str, expected: &Option<String>| -> Result<()> {
        let (Some(expected), Some(head)) = (expected, parent) else {
            return Ok(());
        };
        exec::oid(expected)?;
        match last_commit_for_path(root, &head.to_string(), path)? {
            Some(last) if last == *expected => Ok(()),
            _ => Err(Error::Stale),
        }
    };
    for action in actions {
        match action {
            Action::Create {
                path,
                content,
                executable,
            } => {
                if entry(&tree, path)?.is_some() {
                    return Err(Error::Exists);
                }
                let id = blob(content)?;
                editor
                    .upsert(path.as_str(), mode(*executable), id)
                    .map_err(|_| Error::Storage)?;
            }
            Action::Update {
                path,
                content,
                last_commit_id,
            } => {
                let (kind, _) = regular(entry(&tree, path)?)?;
                check_last(path, last_commit_id)?;
                let id = blob(content)?;
                editor
                    .upsert(path.as_str(), kind, id)
                    .map_err(|_| Error::Storage)?;
            }
            Action::Delete {
                path,
                last_commit_id,
            } => {
                regular(entry(&tree, path)?)?;
                check_last(path, last_commit_id)?;
                editor.remove(path.as_str()).map_err(|_| Error::Storage)?;
            }
            Action::Move {
                from,
                to,
                content,
                last_commit_id,
            } => {
                let (kind, id) = regular(entry(&tree, from)?)?;
                if entry(&tree, to)?.is_some() {
                    return Err(Error::Exists);
                }
                check_last(from, last_commit_id)?;
                let id = match content {
                    Some(c) => blob(c)?,
                    None => id,
                };
                editor
                    .remove(from.as_str())
                    .map_err(|_| Error::Storage)?
                    .upsert(to.as_str(), kind, id)
                    .map_err(|_| Error::Storage)?;
            }
            Action::Chmod { path, executable } => {
                let (_, id) = regular(entry(&tree, path)?)?;
                editor
                    .upsert(path.as_str(), mode(*executable), id)
                    .map_err(|_| Error::Storage)?;
            }
        }
    }
    let new_tree = editor.write().map_err(|_| Error::Storage)?.detach();
    if parent.is_some() && new_tree == base_tree {
        return Err(Error::Unchanged);
    }
    let id = merge::write_commit(
        &repo,
        new_tree,
        parent.into_iter().collect(),
        author,
        committer,
        None,
        message,
    )?;
    Ok(RefUpdate {
        ref_name: reference,
        old_sha: old,
        new_sha: id.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::{Authorized, update_ref};

    fn who() -> Identity {
        Identity::now("Writer", "writer@example.test")
    }

    fn apply(root: &Path, base: &Base, actions: &[Action]) -> Result<String> {
        let update = commit(root, "main", base, actions, "Edit", &who(), &who())?;
        update_ref(root, &Authorized::by_caller(1, &update))?;
        Ok(update.new_sha)
    }

    fn read(root: &Path, sha: &str, path: &str) -> Option<Vec<u8>> {
        let reader = crate::read::Reader::open(root).unwrap();
        reader
            .file(crate::read::oid(sha).unwrap(), path, 1 << 20)
            .ok()
            .and_then(|f| f.content)
    }

    fn create(path: &str, content: &str) -> Action {
        Action::Create {
            path: path.into(),
            content: content.as_bytes().to_vec(),
            executable: false,
        }
    }

    #[test]
    fn actions_build_commits_and_refuse_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::repo::ensure_at(dir.path(), 1).unwrap();
        let first = apply(
            &root,
            &Base::NewBranch { start: None },
            &[create("a.txt", "one\n"), create("dir/b.md", "two\n")],
        )
        .unwrap();
        assert_eq!(read(&root, &first, "a.txt").unwrap(), b"one\n");
        // A second creation of the branch is refused.
        assert!(matches!(
            commit(
                &root,
                "main",
                &Base::NewBranch { start: None },
                &[create("x", "x")],
                "m",
                &who(),
                &who()
            ),
            Err(Error::Exists)
        ));
        let head = Base::Branch {
            head: first.clone(),
        };
        // Existing paths, files on the way and missing files.
        for (actions, error) in [
            (vec![create("a.txt", "x")], "exists"),
            (vec![create("a.txt/c", "x")], "exists"),
            (
                vec![Action::Delete {
                    path: "missing".into(),
                    last_commit_id: None,
                }],
                "missing",
            ),
            (
                vec![Action::Update {
                    path: "dir".into(),
                    content: vec![],
                    last_commit_id: None,
                }],
                "invalid",
            ),
            (vec![create("../x", "x")], "invalid"),
            (vec![create(".git/config", "x")], "invalid"),
            (vec![create("a/b", "x"), create("a", "y")], "invalid"),
            (vec![create("n", "x"), create("n", "y")], "invalid"),
        ] {
            let result = commit(&root, "main", &head, &actions, "m", &who(), &who());
            let ok = match error {
                "exists" => matches!(result, Err(Error::Exists)),
                "missing" => matches!(result, Err(Error::NotFound)),
                _ => matches!(result, Err(Error::Invalid)),
            };
            assert!(ok, "{actions:?} {result:?}");
        }
        // Stale branch head and stale file version.
        let second = apply(
            &root,
            &head,
            &[Action::Update {
                path: "a.txt".into(),
                content: b"uno\n".to_vec(),
                last_commit_id: Some(first.clone()),
            }],
        )
        .unwrap();
        assert!(matches!(
            commit(
                &root,
                "main",
                &head,
                &[create("z", "z")],
                "m",
                &who(),
                &who()
            ),
            Err(Error::Stale)
        ));
        let now = Base::Branch {
            head: second.clone(),
        };
        assert!(matches!(
            commit(
                &root,
                "main",
                &now,
                &[Action::Update {
                    path: "a.txt".into(),
                    content: b"again\n".to_vec(),
                    last_commit_id: Some(first.clone()),
                }],
                "m",
                &who(),
                &who()
            ),
            Err(Error::Stale)
        ));
        // The file's own history decides, not the branch head.
        let third = apply(
            &root,
            &now,
            &[
                Action::Move {
                    from: "dir/b.md".into(),
                    to: "moved/b.md".into(),
                    content: None,
                    last_commit_id: Some(first.clone()),
                },
                Action::Chmod {
                    path: "a.txt".into(),
                    executable: true,
                },
            ],
        )
        .unwrap();
        assert_eq!(read(&root, &third, "moved/b.md").unwrap(), b"two\n");
        assert!(read(&root, &third, "dir/b.md").is_none());
        let reader = crate::read::Reader::open(&root).unwrap();
        let entries = reader
            .entries(crate::read::oid(&third).unwrap(), "", false, 0, 10)
            .unwrap();
        // The emptied directory is gone; the mode changed.
        assert!(!entries.iter().any(|e| e.name == "dir"));
        assert_eq!(
            entries.iter().find(|e| e.name == "a.txt").unwrap().mode,
            "100755"
        );
        // A commit that changes nothing is refused.
        assert!(matches!(
            commit(
                &root,
                "main",
                &Base::Branch { head: third },
                &[Action::Update {
                    path: "a.txt".into(),
                    content: b"uno\n".to_vec(),
                    last_commit_id: None
                }],
                "m",
                &who(),
                &who()
            ),
            Err(Error::Unchanged)
        ));
        assert_eq!(
            last_commit_for_path(&root, &second, "a.txt").unwrap(),
            Some(second.clone())
        );
        assert_eq!(last_commit_for_path(&root, &second, "nope").unwrap(), None);
    }

    #[test]
    fn tree_files_lists_pushed_trees() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::repo::ensure_at(dir.path(), 1).unwrap();
        let base = Base::NewBranch { start: None };
        let sha = apply(
            &root,
            &base,
            &[create("a.md", "x"), create("dir/b.md", "hello")],
        )
        .unwrap();
        let files = tree_files(&root, None, &sha, 10).unwrap();
        let listed: Vec<(&str, u64)> = files.iter().map(|f| (f.path.as_str(), f.size)).collect();
        assert_eq!(listed, [("a.md", 1), ("dir/b.md", 5)]);
        assert!(files.iter().all(|f| f.kind == "blob" && f.mode == "100644"));
        assert!(matches!(
            tree_files(&root, None, &sha, 1),
            Err(Error::Limit)
        ));
        assert!(matches!(
            tree_files(&root, None, &"f".repeat(40), 10),
            Err(Error::NotFound)
        ));
    }

    #[test]
    fn new_branches_start_from_another_branch() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::repo::ensure_at(dir.path(), 2).unwrap();
        let first = apply(
            &root,
            &Base::NewBranch { start: None },
            &[create("README.md", "# Hi\n")],
        )
        .unwrap();
        let update = commit(
            &root,
            "feature",
            &Base::NewBranch {
                start: Some(first.clone()),
            },
            &[create("new.txt", "n\n")],
            "Add",
            &who(),
            &who(),
        )
        .unwrap();
        assert_eq!(update.ref_name, "refs/heads/feature");
        assert_eq!(update.old_sha, bigit_core::refs::ZERO);
        update_ref(&root, &Authorized::by_caller(1, &update)).unwrap();
        assert_eq!(
            read(&root, &update.new_sha, "README.md").unwrap(),
            b"# Hi\n"
        );
        assert!(validate(&vec![create("f", "x"); MAX_ACTIONS + 1]).is_err());
        assert!(matches!(
            validate(&[Action::Create {
                path: "big".into(),
                content: vec![0; MAX_FILE + 1],
                executable: false
            }]),
            Err(Error::Limit)
        ));
    }
}

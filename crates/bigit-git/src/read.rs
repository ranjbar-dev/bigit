//! Read a bounded snapshot of immutable Git objects. Refs never reach a revision expression unchecked.
use crate::repo::command;
use gix::{ObjectId, Repository};
use std::{
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not found")]
    Missing,
    #[error("invalid input")]
    Invalid,
    #[error("result too large")]
    Limit,
    #[error("stored content does not match its object ID")]
    Corrupt,
    #[error("repository unavailable")]
    Storage,
    #[error("I/O failure")]
    Io(#[from] io::Error),
}
type Result<T> = std::result::Result<T, Error>;

pub fn path_valid(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && path.split('/').count() <= 128
        && path.split('/').all(|part| {
            !part.is_empty()
                && part.len() <= 255
                && !matches!(part, "." | "..")
                && !part.eq_ignore_ascii_case(".git")
                && !part.contains(['\\', ':'])
                && !part.chars().any(char::is_control)
        })
}
pub fn oid(hex: &str) -> Result<ObjectId> {
    ObjectId::from_hex(hex.as_bytes()).map_err(|_| Error::Invalid)
}

pub fn bounded(cmd: &mut Command, max: usize) -> Result<Vec<u8>> {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut bytes = Vec::new();
    let result = child
        .stdout
        .take()
        .ok_or(Error::Storage)?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes);
    if bytes.len() > max || result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    if bytes.len() > max {
        return Err(Error::Limit);
    }
    if !status.success() {
        return Err(Error::Missing);
    }
    Ok(bytes)
}

pub struct Entry {
    pub id: String,
    pub name: String,
    pub path: String,
    pub kind: &'static str,
    pub mode: String,
}
pub struct File {
    pub id: String,
    pub size: u64,
    pub content: Option<Vec<u8>>,
}
#[derive(Clone)]
pub struct Commit {
    pub id: String,
    pub message: String,
    pub parent_ids: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    pub authored_at: String,
    pub committer_name: String,
    pub committer_email: String,
    pub committed_at: String,
}
fn date(seconds: i64) -> Result<String> {
    OffsetDateTime::from_unix_timestamp(seconds)
        .map_err(|_| Error::Invalid)?
        .format(&Rfc3339)
        .map_err(|_| Error::Invalid)
}
/// How much a repository holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Statistics {
    pub commits: u64,
    pub branches: u64,
    pub tags: u64,
    /// Objects on disk, loose and packed.
    pub bytes: u64,
}

/// Counts branches, tags and stored bytes, and the commits reachable from `head`.
pub fn statistics(root: &Path, head: Option<ObjectId>) -> Result<Statistics> {
    let number = |text: &str| text.trim().parse::<u64>().map_err(|_| Error::Storage);
    let refs = |prefix: &str| -> Result<u64> {
        let out = bounded(
            command(root).args(["for-each-ref", "--format=x", prefix]),
            16 * 1024 * 1024,
        )?;
        Ok(out.iter().filter(|b| **b == b'x').count() as u64)
    };
    let commits = match head {
        Some(id) => {
            let out = bounded(
                command(root).args(["rev-list", "--count", &id.to_string(), "--"]),
                64,
            )?;
            number(std::str::from_utf8(&out).map_err(|_| Error::Storage)?)?
        }
        None => 0,
    };
    let objects = bounded(command(root).args(["count-objects", "-v"]), 4096)?;
    let mut kib = 0;
    for line in String::from_utf8_lossy(&objects).lines() {
        if let Some(("size" | "size-pack", value)) = line.split_once(':') {
            kib += number(value)?;
        }
    }
    Ok(Statistics {
        commits,
        branches: refs("refs/heads/")?,
        tags: refs("refs/tags/")?,
        bytes: kib * 1024,
    })
}

/// Git processes that look up last commits at the same time, per request.
const LAST_COMMIT_JOBS: usize = 4;

pub struct Reader<'a> {
    repo: Repository,
    root: &'a Path,
}
impl<'a> Reader<'a> {
    pub fn open(root: &'a Path) -> Result<Self> {
        let repo = gix::open(root).map_err(|_| Error::Storage)?;
        Ok(Self { repo, root })
    }
    pub fn resolve(&self, name: &str) -> Result<ObjectId> {
        if name.len() == 40 && name.bytes().all(|b| b.is_ascii_hexdigit()) {
            let id = ObjectId::from_hex(name.as_bytes()).map_err(|_| Error::Invalid)?;
            // Do not expose objects left behind by a deleted ref or a rejected push.
            let out = bounded(
                command(self.root).args([
                    "for-each-ref",
                    "--count=1",
                    "--format=%(objectname)",
                    "--contains",
                    name,
                    "refs/heads",
                    "refs/tags",
                ]),
                100,
            )?;
            if out.is_empty() {
                return Err(Error::Missing);
            }
            return Ok(id);
        }
        if !bigit_core::refs::valid(name, false) {
            return Err(Error::Invalid);
        }
        for namespace in ["heads", "tags"] {
            let full = format!("refs/{namespace}/{name}");
            if let Ok(reference) = self.repo.find_reference(full.as_str()) {
                let commit = reference
                    .into_fully_peeled_id()
                    .map_err(|_| Error::Missing)?
                    .object()
                    .map_err(|_| Error::Missing)?
                    .peel_to_commit()
                    .map_err(|_| Error::Missing)?;
                return Ok(commit.id);
            }
        }
        Err(Error::Missing)
    }
    fn tree(&self, id: ObjectId) -> Result<gix::Tree<'_>> {
        self.repo
            .find_commit(id)
            .map_err(|_| Error::Missing)?
            .tree()
            .map_err(|_| Error::Storage)
    }
    pub fn entries(
        &self,
        id: ObjectId,
        path: &str,
        recursive: bool,
        skip: usize,
        limit: usize,
    ) -> Result<Vec<Entry>> {
        let mut tree = self.tree(id)?;
        if !path.is_empty() {
            if !path_valid(path) {
                return Err(Error::Invalid);
            }
            tree = tree
                .lookup_entry_by_path(path)
                .map_err(|_| Error::Storage)?
                .ok_or(Error::Missing)?
                .object()
                .map_err(|_| Error::Storage)?
                .try_into_tree()
                .map_err(|_| Error::Missing)?;
        }
        let mut entries = Vec::new();
        let mut offset = skip;
        Self::walk(tree, path, recursive, &mut offset, limit, &mut entries)?;
        Ok(entries)
    }
    fn walk(
        tree: gix::Tree<'_>,
        prefix: &str,
        recursive: bool,
        skip: &mut usize,
        limit: usize,
        out: &mut Vec<Entry>,
    ) -> Result<()> {
        for item in tree.iter() {
            if out.len() >= limit {
                break;
            }
            let entry = item.map_err(|_| Error::Storage)?;
            let Ok(name) = std::str::from_utf8(entry.filename()) else {
                continue;
            };
            let path = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix}/{name}")
            };
            if !path_valid(&path) {
                continue;
            }
            let mode = entry.mode();
            let kind = if mode.is_tree() {
                "tree"
            } else if mode.is_commit() {
                "commit"
            } else {
                "blob"
            };
            if *skip > 0 {
                *skip -= 1;
            } else {
                out.push(Entry {
                    id: entry.object_id().to_string(),
                    name: name.into(),
                    path: path.clone(),
                    kind,
                    mode: format!("{:06o}", mode.value()),
                });
            }
            if recursive && mode.is_tree() && out.len() < limit {
                let nested = entry
                    .object()
                    .map_err(|_| Error::Storage)?
                    .try_into_tree()
                    .map_err(|_| Error::Storage)?;
                Self::walk(nested, &path, true, skip, limit, out)?;
            }
        }
        Ok(())
    }
    pub fn file(&self, id: ObjectId, path: &str, max: u64) -> Result<File> {
        if !path_valid(path) {
            return Err(Error::Invalid);
        }
        let entry = self
            .tree(id)?
            .lookup_entry_by_path(path)
            .map_err(|_| Error::Storage)?
            .ok_or(Error::Missing)?;
        if entry.mode().is_tree() || entry.mode().is_commit() {
            return Err(Error::Missing);
        }
        let oid = entry.object_id();
        let size = self
            .repo
            .find_header(oid)
            .map_err(|_| Error::Storage)?
            .size();
        let content = if size <= max {
            Some(
                self.repo
                    .find_blob(oid)
                    .map_err(|_| Error::Storage)?
                    .take_data(),
            )
        } else {
            None
        };
        Ok(File {
            id: oid.to_string(),
            size,
            content,
        })
    }
    pub fn commit(&self, id: ObjectId) -> Result<Commit> {
        let commit = self.repo.find_commit(id).map_err(|_| Error::Missing)?;
        let a = commit.author().map_err(|_| Error::Invalid)?;
        let c = commit.committer().map_err(|_| Error::Invalid)?;
        let text = commit.message_raw().map_err(|_| Error::Invalid)?;
        if text.len() > 256 * 1024 {
            return Err(Error::Limit);
        }
        Ok(Commit {
            id: id.to_string(),
            message: String::from_utf8_lossy(text).into_owned(),
            parent_ids: commit.parent_ids().map(|p| p.to_string()).collect(),
            author_name: a.name.to_string(),
            author_email: a.email.to_string(),
            authored_at: date(a.time().map_err(|_| Error::Invalid)?.seconds)?,
            committer_name: c.name.to_string(),
            committer_email: c.email.to_string(),
            committed_at: date(c.time().map_err(|_| Error::Invalid)?.seconds)?,
        })
    }
    /// The newest commit reachable from `head` that touched each of `paths` (as Gitaly
    /// does it: one path-limited walk per entry, a few at a time).
    pub fn last_commits(&self, head: ObjectId, paths: &[String]) -> Result<Vec<Commit>> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        if !paths.iter().all(|p| path_valid(p)) {
            return Err(Error::Invalid);
        }
        let (root, head) = (self.root, head.to_string());
        let find = |path: &String| -> Result<ObjectId> {
            let out = bounded(
                command(root).args(["rev-list", "--max-count=1", &head, "--", path]),
                64,
            )?;
            let id = std::str::from_utf8(&out).map_err(|_| Error::Storage)?;
            ObjectId::from_hex(id.trim().as_bytes()).map_err(|_| Error::Missing)
        };
        let size = paths.len().div_ceil(LAST_COMMIT_JOBS);
        let ids = std::thread::scope(|scope| {
            let jobs: Vec<_> = paths
                .chunks(size)
                .map(|chunk| scope.spawn(|| chunk.iter().map(find).collect::<Result<Vec<_>>>()))
                .collect();
            jobs.into_iter()
                .map(|job| job.join().map_err(|_| Error::Storage)?)
                .collect::<Result<Vec<_>>>()
        })?;
        ids.into_iter()
            .flatten()
            .map(|id| self.commit(id))
            .collect()
    }
    pub fn commits(
        &self,
        range: &str,
        path: Option<&str>,
        skip: usize,
        count: usize,
        since: Option<i64>,
        until: Option<i64>,
    ) -> Result<Vec<Commit>> {
        if !range.split("..").all(bigit_core::refs::oid) || range.len() > 82 {
            return Err(Error::Invalid);
        }
        let mut cmd = command(self.root);
        cmd.arg("rev-list")
            .arg(format!("--skip={skip}"))
            .arg(format!("--max-count={count}"));
        if let Some(value) = since {
            cmd.arg(format!("--since=@{value}"));
        }
        if let Some(value) = until {
            cmd.arg(format!("--until=@{value}"));
        }
        cmd.arg(range).arg("--");
        if let Some(path) = path {
            if !path_valid(path) {
                return Err(Error::Invalid);
            }
            cmd.arg(path);
        }
        let ids = bounded(&mut cmd, count * 42)?;
        ids.split(|b| *b == b'\n')
            .filter(|s| !s.is_empty())
            .map(|s| self.commit(ObjectId::from_hex(s).map_err(|_| Error::Storage)?))
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unsafe_paths() {
        for path in [
            "",
            "/a",
            "../a",
            "a/../b",
            "a\\b",
            ".Git/config",
            "a\0b",
            "C:/test",
            "a//b",
        ] {
            assert!(!path_valid(path))
        }
        assert!(path_valid("a/b c.ext"))
    }
}

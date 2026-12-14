//! Blocking Git operations. Revisions are resolved before mutation. update-ref
//! compares the current object ID so concurrent updates cannot be lost.
use super::*;
use bigit_git::repo;
use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
};
use tokio::sync::{OnceCell, Semaphore};

#[cfg(test)]
static TEST_ROOTS: std::sync::Mutex<std::collections::BTreeMap<i64, PathBuf>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());
#[cfg(test)]
pub(crate) struct TestStorage(i64);
#[cfg(test)]
impl Drop for TestStorage {
    fn drop(&mut self) {
        TEST_ROOTS.lock().unwrap().remove(&self.0);
    }
}
#[cfg(test)]
pub(crate) fn test_storage(id: i64, path: &std::path::Path) -> TestStorage {
    assert!(TEST_ROOTS.lock().unwrap().insert(id, path.into()).is_none());
    TestStorage(id)
}

pub(crate) fn root(id: i64) -> Result<PathBuf> {
    #[cfg(test)]
    if let Some(path) = TEST_ROOTS.lock().map_err(|_| ERROR)?.get(&id) {
        return repo::ensure_at(path, id).map_err(|_| ERROR);
    }
    repo::ensure(id).map_err(|_| ERROR)
}

/// The wiki repository of project `id` or the repository of snippet `id`, created on
/// first use. Tests map wikis like their project and snippets under `-id`.
pub(crate) fn kind_root(kind: repo::Kind, id: i64) -> Result<PathBuf> {
    #[cfg(test)]
    {
        let key = if kind == repo::Kind::Snippet { -id } else { id };
        if let Some(path) = TEST_ROOTS.lock().map_err(|_| ERROR)?.get(&key) {
            return repo::ensure_kind_at(path, kind, id).map_err(|_| ERROR);
        }
    }
    repo::ensure_kind(kind, id).map_err(|_| ERROR)
}

pub(crate) async fn run<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    static LIMIT: OnceCell<Arc<Semaphore>> = OnceCell::const_new();
    let permit = LIMIT
        .get_or_init(|| async { Arc::new(Semaphore::new(8)) })
        .await
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| ERROR)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        f()
    })
    .await
    .map_err(|_| ERROR)?
}

/// Stop and reap the child on a rejected record or when the page is full.
pub(super) fn stream(cmd: &mut Command, mut visit: impl FnMut(&str) -> Result<bool>) -> Result<()> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ERROR)?;
    let output = child.stdout.take().ok_or(ERROR)?;
    for line in BufReader::new(output).lines() {
        match line.map_err(|_| ERROR).and_then(|s| visit(&s)) {
            Ok(true) => {}
            stop => {
                let _ = child.kill();
                let _ = child.wait();
                return stop.map(|_| ());
            }
        }
    }
    if child.wait().map_err(|_| ERROR)?.success() {
        Ok(())
    } else {
        Err(ERROR)
    }
}

pub(super) fn list(
    id: i64,
    tag: bool,
    after: Option<String>,
    limit: i64,
) -> Result<Vec<(String, String)>> {
    let root = root(id)?;
    let prefix = full(tag, "");
    let mut rows = Vec::new();
    // for-each-ref defaults to bytewise refname order. Stream old Git versions
    // as well: --start-after is unavailable in some distribution packages.
    stream(
        repo::command(&root).args(["for-each-ref", "--format=%(refname) %(objectname)", &prefix]),
        |line| {
            let (reference, oid) = line.split_once(' ').ok_or(ERROR)?;
            let name = reference.strip_prefix(&prefix).ok_or(ERROR)?;
            if after.as_deref().is_none_or(|a| name > a) {
                rows.push((name.to_owned(), oid.to_owned()))
            }
            Ok(rows.len() < (limit as usize))
        },
    )?;
    Ok(rows)
}

fn rev(root: &std::path::Path, reference: &str) -> Result<String> {
    let output = repo::command(root)
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            reference,
        ])
        .output()
        .map_err(|_| ERROR)?;
    if !output.status.success() {
        return Err(HIDDEN);
    }
    let id = std::str::from_utf8(&output.stdout)
        .map_err(|_| ERROR)?
        .trim();
    names::oid(id).then(|| id.to_owned()).ok_or(ERROR)
}

pub(crate) fn resolve(id: i64, start: &str) -> Result<String> {
    let root = root(id)?;
    if names::oid(start) || names::parse(start).is_some() {
        return rev(&root, &format!("{start}^{{commit}}"));
    }
    for tag in [false, true] {
        match rev(&root, &format!("{}^{{commit}}", full(tag, start))) {
            Err(HIDDEN) => continue,
            result => return result,
        }
    }
    Err(HIDDEN)
}

pub(super) fn deletion(id: i64, reference: String) -> Result<RefUpdate> {
    let old_sha = rev(&root(id)?, &reference)?;
    Ok(RefUpdate {
        ref_name: reference,
        old_sha,
        new_sha: ZERO.into(),
    })
}

pub(super) fn write(id: i64, update: RefUpdate) -> Result<()> {
    let output = repo::command(&root(id)?)
        .args([
            "update-ref",
            "--no-deref",
            &update.ref_name,
            &update.new_sha,
            &update.old_sha,
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| ERROR)?;
    output.success().then_some(()).ok_or(Status::CONFLICT)
}

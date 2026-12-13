//! Commit comparison for merge requests: merge base, ancestry, ahead/behind
//! counts and the paginated commit list of `base..head`.
//!
//! All functions are blocking: call them inside `spawn_blocking` (the server
//! uses `refs::storage::run`). Object ids must be lowercase 40-digit hex and
//! are validated before any process starts.
use crate::{
    error::{Error, Result},
    exec,
};
use gix::ObjectId;
use std::path::Path;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Hard cap on how deep the commit list of one merge request can be paged.
pub const MAX_COMMITS: usize = 10_000;
/// Largest page of [`commits`].
pub const MAX_PAGE: usize = 100;
const MAX_MESSAGE: usize = 64 * 1024;

/// The best common ancestor of `a` and `b`, or `None` for unrelated
/// histories.
pub fn merge_base(root: &Path, a: &str, b: &str) -> Result<Option<String>> {
    exec::oid(a)?;
    exec::oid(b)?;
    let (status, out) = exec::output(
        exec::git(root).args(["merge-base", "--end-of-options", a, b]),
        128,
    )?;
    match status.code() {
        Some(0) => Ok(Some(exec::parse_oid(&out)?.to_string())),
        Some(1) if out.is_empty() => Ok(None),
        _ => Err(Error::NotFound),
    }
}

/// Whether `ancestor` is reachable from `descendant` (a commit is its own
/// ancestor).
pub fn is_ancestor(root: &Path, ancestor: &str, descendant: &str) -> Result<bool> {
    exec::oid(ancestor)?;
    exec::oid(descendant)?;
    let (status, _) = exec::output(
        exec::git(root).args([
            "merge-base",
            "--is-ancestor",
            "--end-of-options",
            ancestor,
            descendant,
        ]),
        0,
    )?;
    match status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(Error::NotFound),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AheadBehind {
    /// Commits in `head` that are not in `base`.
    pub ahead: u64,
    /// Commits in `base` that are not in `head`.
    pub behind: u64,
}

/// Counts with one `rev-list --left-right --count` walk.
pub fn ahead_behind(root: &Path, base: &str, head: &str) -> Result<AheadBehind> {
    exec::oid(base)?;
    exec::oid(head)?;
    let out = exec::success(
        exec::git(root).args([
            "rev-list",
            "--left-right",
            "--count",
            &format!("{base}...{head}"),
            "--",
        ]),
        64,
    )?;
    let text = std::str::from_utf8(&out).map_err(|_| Error::Storage)?;
    let mut parts = text.split_whitespace().map(str::parse::<u64>);
    match (parts.next(), parts.next()) {
        (Some(Ok(behind)), Some(Ok(ahead))) => Ok(AheadBehind { ahead, behind }),
        _ => Err(Error::Storage),
    }
}

/// Number of commits in `base..head`, saturating at `cap`.
pub fn count(root: &Path, base: &str, head: &str, cap: usize) -> Result<u64> {
    exec::oid(base)?;
    exec::oid(head)?;
    let out = exec::success(
        exec::git(root).args([
            "rev-list",
            "--count",
            &format!("--max-count={cap}"),
            &format!("{base}..{head}"),
            "--",
        ]),
        32,
    )?;
    std::str::from_utf8(&out)
        .map_err(|_| Error::Storage)?
        .trim()
        .parse()
        .map_err(|_| Error::Storage)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInfo {
    pub id: String,
    pub parent_ids: Vec<String>,
    /// First line of the message.
    pub title: String,
    /// The message after the title and the blank line that follows it.
    pub body: String,
    /// The full message, truncated to 64 KiB.
    pub message: String,
    pub author_name: String,
    pub author_email: String,
    /// RFC 3339, UTC.
    pub authored_at: String,
    pub committer_name: String,
    pub committer_email: String,
    /// RFC 3339, UTC.
    pub committed_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitPage {
    /// Newest first (Git's default order, as in GitLab's MR commit list).
    pub commits: Vec<CommitInfo>,
    /// `skip` value of the next page, if there is one within [`MAX_COMMITS`].
    pub next_skip: Option<usize>,
}

fn date(seconds: i64) -> Result<String> {
    OffsetDateTime::from_unix_timestamp(seconds)
        .map_err(|_| Error::Storage)?
        .format(&Rfc3339)
        .map_err(|_| Error::Storage)
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Splits a commit message like `git log --format=%s/%b`.
pub(crate) fn split_message(message: &str) -> (String, String) {
    let message = message.trim_start_matches('\n');
    match message.split_once('\n') {
        Some((title, rest)) => (
            title.trim_end_matches('\r').to_owned(),
            rest.trim_start_matches(['\r', '\n']).trim_end().to_owned(),
        ),
        None => (message.trim_end().to_owned(), String::new()),
    }
}

pub(crate) fn info(repo: &gix::Repository, id: ObjectId) -> Result<CommitInfo> {
    let commit = repo.find_commit(id).map_err(|_| Error::NotFound)?;
    let author = commit.author().map_err(|_| Error::Storage)?;
    let committer = commit.committer().map_err(|_| Error::Storage)?;
    let raw = commit.message_raw().map_err(|_| Error::Storage)?;
    let mut end = raw.len().min(MAX_MESSAGE);
    while end < raw.len() && end > 0 && (raw[end] & 0xc0) == 0x80 {
        end -= 1;
    }
    let message = lossy(&raw[..end]);
    let (title, body) = split_message(&message);
    Ok(CommitInfo {
        id: id.to_string(),
        parent_ids: commit.parent_ids().map(|p| p.to_string()).collect(),
        title,
        body,
        message,
        author_name: lossy(author.name),
        author_email: lossy(author.email),
        authored_at: date(author.time().map_err(|_| Error::Storage)?.seconds)?,
        committer_name: lossy(committer.name),
        committer_email: lossy(committer.email),
        committed_at: date(committer.time().map_err(|_| Error::Storage)?.seconds)?,
    })
}

/// One page of the commits in `base..head` (all ancestors of `head` when
/// `base` is `None`). One `rev-list` process lists the ids; the commits are
/// then decoded in-process, so there is no process per commit.
pub fn commits(
    root: &Path,
    base: Option<&str>,
    head: &str,
    skip: usize,
    limit: usize,
) -> Result<CommitPage> {
    exec::oid(head)?;
    if let Some(base) = base {
        exec::oid(base)?;
    }
    if !(1..=MAX_PAGE).contains(&limit) || skip >= MAX_COMMITS {
        return Err(Error::Invalid);
    }
    let take = limit.min(MAX_COMMITS - skip);
    let range = match base {
        Some(base) => format!("{base}..{head}"),
        None => head.to_owned(),
    };
    let mut cmd = exec::git(root);
    cmd.args([
        "rev-list",
        &format!("--skip={skip}"),
        &format!("--max-count={}", take + 1),
        &range,
        "--",
    ]);
    let out = exec::success(&mut cmd, (take + 1) * 41)?;
    let mut ids = out
        .split(|b| *b == b'\n')
        .filter(|s| !s.is_empty())
        .map(exec::parse_oid)
        .collect::<Result<Vec<_>>>()?;
    let more = ids.len() > take;
    ids.truncate(take);
    let repo = gix::open(root).map_err(|_| Error::Storage)?;
    let commits = ids
        .into_iter()
        .map(|id| info(&repo, id))
        .collect::<Result<Vec<_>>>()?;
    let next = skip + commits.len();
    Ok(CommitPage {
        next_skip: (more && next < MAX_COMMITS).then_some(next),
        commits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_split_like_git() {
        assert_eq!(split_message("t"), ("t".into(), String::new()));
        assert_eq!(
            split_message("title\r\n\r\nbody\nmore\n"),
            ("title".into(), "body\nmore".into())
        );
        assert_eq!(
            split_message("\ntitle\nbody"),
            ("title".into(), "body".into())
        );
    }
}

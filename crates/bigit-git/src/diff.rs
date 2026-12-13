//! Merge request diffs with GitLab-compatible positions.
//!
//! The file list (paths, status, modes, blob ids, rename similarity and line
//! counts) comes from one `git diff-tree --raw --numstat -M -z` process that
//! is parsed as a stream. Hunks are computed in-process from the two blobs
//! with the histogram algorithm, so there is no process per file, and a blob
//! is only loaded after its size header is checked against the limits.
//!
//! Every file carries `file_hash`, the SHA-1 hex digest of its path (new path,
//! old path for deletions), and every line a `line_code` of the form
//! `<file_hash>_<old>_<new>`, where `<old>` and `<new>` are the old and new
//! line counters at that line (GitLab's `Gitlab::Git.diff_line_code`). Both
//! are stable across requests for the same diff, so discussion positions can
//! be anchored to them.
//!
//! All functions are blocking: call them inside `spawn_blocking`.
use crate::{
    error::{Error, Result},
    exec,
};
use gix::diff::blob::{Algorithm, Diff as LineDiff, InternedInput};
use std::{collections::HashMap, ops::Range, path::Path};

/// Rename detection gives up above this many candidate pairs, like Git's
/// default `diff.renameLimit`.
const RENAME_LIMIT: &str = "-l1000";
/// Largest single NUL-terminated record accepted from `diff-tree`.
const MAX_RECORD: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
    Renamed,
    Copied,
    /// The entry changed between file, symlink and submodule.
    TypeChanged,
}

impl FileStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Deleted => "deleted",
            Self::Modified => "modified",
            Self::Renamed => "renamed",
            Self::Copied => "copied",
            Self::TypeChanged => "type_changed",
        }
    }
}

/// One changed file without its content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStat {
    pub old_path: String,
    /// Equal to `old_path` for deleted files, as in GitLab.
    pub new_path: String,
    pub status: FileStatus,
    /// Six octal digits, `000000` when the side does not exist.
    pub old_mode: String,
    pub new_mode: String,
    /// Blob ids, forty zeros when the side does not exist.
    pub old_id: String,
    pub new_id: String,
    /// Rename or copy similarity in percent.
    pub similarity: Option<u8>,
    pub additions: u32,
    pub deletions: u32,
    pub binary: bool,
    /// SHA-1 hex digest of the file path, see [`file_hash`].
    pub file_hash: String,
}

impl FileStat {
    fn mode(text: &str) -> u32 {
        u32::from_str_radix(text, 8).unwrap_or(0)
    }
    pub fn submodule(&self) -> bool {
        Self::mode(&self.old_mode) & 0o170000 == 0o160000
            || Self::mode(&self.new_mode) & 0o170000 == 0o160000
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffStats {
    /// At most `max_files` entries, in Git's path order.
    pub files: Vec<FileStat>,
    /// Number of changed files, including those beyond `max_files`.
    pub total_files: usize,
    /// More files changed than were returned.
    pub overflow: bool,
    /// Sums over the returned files.
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

impl LineKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Context => "context",
            Self::Added => "new",
            Self::Removed => "old",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    /// Line number in the old file; `None` for added lines.
    pub old_line: Option<u32>,
    /// Line number in the new file; `None` for removed lines.
    pub new_line: Option<u32>,
    /// The line without its `\n` terminator. A `\r` of a CRLF line is kept,
    /// so an end-of-line change stays visible. Invalid UTF-8 is replaced.
    pub text: String,
    /// The line is the last one of its file and has no terminator ("\ No
    /// newline at end of file").
    pub no_newline: bool,
    /// `<file_hash>_<old counter>_<new counter>`, see the module docs.
    pub line_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// 1-based first line; for an empty range Git's convention of the line
    /// before applies (`@@ -0,0 +1,3 @@` for a new file).
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    /// `@@ -a,b +c,d @@`.
    pub header: String,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub stat: FileStat,
    /// A blob exceeds `max_blob_bytes` or the rendered file exceeds
    /// `max_file_bytes`. No hunks, and [`file_diff`] cannot expand it; the
    /// raw patch or blob download is the fallback.
    pub too_large: bool,
    /// The file exceeds `max_file_lines` or the diff-wide budget ran out
    /// before this file. No hunks; [`file_diff`] returns them on request.
    pub collapsed: bool,
    /// One side is a submodule (gitlink); there are no hunks.
    pub submodule: bool,
    pub hunks: Vec<Hunk>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diff {
    pub files: Vec<FileDiff>,
    pub total_files: usize,
    pub overflow: bool,
    pub additions: u64,
    pub deletions: u64,
}

/// Limits for one diff. The defaults follow GitLab's diff limits; the docs
/// do not set other values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffLimits {
    /// Files listed; further files only count towards `total_files`.
    pub max_files: usize,
    /// Rendered lines across all files before later files are collapsed.
    pub max_lines: usize,
    /// Rendered bytes across all files before later files are collapsed.
    pub max_bytes: usize,
    /// Rendered lines of one file before it is collapsed.
    pub max_file_lines: usize,
    /// Rendered bytes of one file before it is too large.
    pub max_file_bytes: usize,
    /// Blobs larger than this are never loaded.
    pub max_blob_bytes: u64,
    /// Unchanged lines around each change.
    pub context_lines: u32,
}

impl Default for DiffLimits {
    fn default() -> Self {
        Self {
            max_files: 1_000,
            max_lines: 50_000,
            max_bytes: 5 * 1024 * 1024,
            max_file_lines: 5_000,
            max_file_bytes: 200 * 1024,
            max_blob_bytes: 5 * 1024 * 1024,
            context_lines: 3,
        }
    }
}

impl DiffLimits {
    fn valid(&self) -> bool {
        (1..=100_000).contains(&self.max_files)
            && self.context_lines <= 100
            && self.max_blob_bytes <= 256 * 1024 * 1024
    }
}

/// SHA-1 hex digest of a path, GitLab's `file_hash` and `file_identifier_hash`.
pub fn file_hash(path: &str) -> String {
    let mut hasher = gix::hash::hasher(gix::hash::Kind::Sha1);
    hasher.update(path.as_bytes());
    match hasher.try_finalize() {
        Ok(id) => id.to_string(),
        // Only a SHA-1 collision attack on the path text itself ends up here.
        Err(_) => String::new(),
    }
}

/// GitLab's `line_code`: `<sha1(path)>_<old>_<new>`.
pub fn line_code(path: &str, old: u32, new: u32) -> String {
    format!("{}_{old}_{new}", file_hash(path))
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn status(letter: u8) -> Result<FileStatus> {
    Ok(match letter {
        b'A' => FileStatus::Added,
        b'D' => FileStatus::Deleted,
        b'M' => FileStatus::Modified,
        b'R' => FileStatus::Renamed,
        b'C' => FileStatus::Copied,
        b'T' => FileStatus::TypeChanged,
        _ => return Err(Error::Storage),
    })
}

struct Raw {
    old_mode: String,
    new_mode: String,
    old_id: String,
    new_id: String,
    status: FileStatus,
    similarity: Option<u8>,
}

fn header(record: &[u8]) -> Result<Raw> {
    let text = std::str::from_utf8(record.strip_prefix(b":").ok_or(Error::Storage)?)
        .map_err(|_| Error::Storage)?;
    let mut parts = text.split(' ');
    let mut next = || parts.next().ok_or(Error::Storage);
    let (old_mode, new_mode, old_id, new_id, kind) = (next()?, next()?, next()?, next()?, next()?);
    exec::oid(old_id).map_err(|_| Error::Storage)?;
    exec::oid(new_id).map_err(|_| Error::Storage)?;
    let letter = *kind.as_bytes().first().ok_or(Error::Storage)?;
    Ok(Raw {
        old_mode: old_mode.to_owned(),
        new_mode: new_mode.to_owned(),
        old_id: old_id.to_owned(),
        new_id: new_id.to_owned(),
        status: status(letter)?,
        similarity: kind.get(1..).and_then(|s| s.parse().ok()),
    })
}

/// Added and deleted line counts; `None` for binary files.
type Counts = Option<(u32, u32)>;

fn counts(record: &[u8]) -> Result<(Counts, &[u8])> {
    let mut parts = record.splitn(3, |b| *b == b'\t');
    let (add, del, path) = (
        parts.next().ok_or(Error::Storage)?,
        parts.next().ok_or(Error::Storage)?,
        parts.next().ok_or(Error::Storage)?,
    );
    if add == b"-" && del == b"-" {
        return Ok((None, path));
    }
    let number = |b: &[u8]| -> Result<u32> {
        std::str::from_utf8(b)
            .map_err(|_| Error::Storage)?
            .parse()
            .map_err(|_| Error::Storage)
    };
    Ok((Some((number(add)?, number(del)?)), path))
}

enum State {
    Any,
    Path(Raw),
    Destination(Raw, String),
    NumOld(Counts),
    NumNew(Counts),
}

/// Runs one `diff-tree` and returns at most `max_files` entries plus the
/// total number of changed files.
pub(crate) fn scan(
    root: &Path,
    base: &str,
    head: &str,
    paths: &[&str],
    numstat: bool,
    max_files: usize,
) -> Result<(Vec<FileStat>, usize)> {
    exec::oid(base)?;
    exec::oid(head)?;
    if !paths.iter().all(|p| exec::path_valid(p)) {
        return Err(Error::Invalid);
    }
    let mut cmd = exec::git(root);
    cmd.args([
        "diff-tree",
        "-r",
        "-z",
        "--no-abbrev",
        "--raw",
        "-M",
        RENAME_LIMIT,
        "--no-ext-diff",
        "--no-textconv",
        "--ignore-submodules=none",
        "--diff-algorithm=histogram",
    ]);
    if numstat {
        cmd.arg("--numstat");
    }
    cmd.args([base, head, "--"]).args(paths);
    let mut list = List {
        files: Vec::new(),
        index: HashMap::new(),
        total: 0,
        max: max_files,
    };
    let mut state = State::Any;
    // Raw entries come first, then the numstat section in the same order.
    // Numstat values are matched by new path, so entries beyond `max_files`
    // cost no memory.
    exec::records(&mut cmd, MAX_RECORD, |record| {
        state = match std::mem::replace(&mut state, State::Any) {
            State::Any if record.first() == Some(&b':') => State::Path(header(record)?),
            State::Any => {
                let (value, path) = counts(record)?;
                if path.is_empty() {
                    State::NumOld(value)
                } else {
                    list.count(path, value);
                    State::Any
                }
            }
            State::Path(raw) => {
                let path = lossy(record);
                if matches!(raw.status, FileStatus::Renamed | FileStatus::Copied) {
                    State::Destination(raw, path)
                } else {
                    list.push(raw, path.clone(), path);
                    State::Any
                }
            }
            State::Destination(raw, old) => {
                list.push(raw, old, lossy(record));
                State::Any
            }
            State::NumOld(value) => State::NumNew(value),
            State::NumNew(value) => {
                list.count(record, value);
                State::Any
            }
        };
        Ok(true)
    })?;
    if !matches!(state, State::Any) {
        return Err(Error::Storage);
    }
    Ok((list.files, list.total))
}

struct List {
    files: Vec<FileStat>,
    index: HashMap<String, usize>,
    total: usize,
    max: usize,
}

impl List {
    fn push(&mut self, raw: Raw, old_path: String, new_path: String) {
        self.total += 1;
        if self.files.len() >= self.max {
            return;
        }
        let hashed = if raw.status == FileStatus::Deleted {
            &old_path
        } else {
            &new_path
        };
        let stat = FileStat {
            file_hash: file_hash(hashed),
            old_path,
            new_path,
            status: raw.status,
            old_mode: raw.old_mode,
            new_mode: raw.new_mode,
            old_id: raw.old_id,
            new_id: raw.new_id,
            similarity: raw.similarity,
            additions: 0,
            deletions: 0,
            binary: false,
        };
        self.index.insert(stat.new_path.clone(), self.files.len());
        self.files.push(stat);
    }

    fn count(&mut self, path: &[u8], value: Counts) {
        if let Some(&i) = self.index.get(lossy(path).as_str()) {
            let file = &mut self.files[i];
            match value {
                Some((add, del)) => (file.additions, file.deletions) = (add, del),
                None => file.binary = true,
            }
        }
    }
}

/// The changed files of `base..head` with line counts, without content. One
/// process, no blobs are loaded in this process. Use it for file trees,
/// commit lists and MR list badges.
pub fn diff_stats(root: &Path, base: &str, head: &str, max_files: usize) -> Result<DiffStats> {
    if !(1..=100_000).contains(&max_files) {
        return Err(Error::Invalid);
    }
    let (files, total_files) = scan(root, base, head, &[], true, max_files)?;
    Ok(DiffStats {
        additions: files.iter().map(|f| u64::from(f.additions)).sum(),
        deletions: files.iter().map(|f| u64::from(f.deletions)).sum(),
        overflow: total_files > files.len(),
        total_files,
        files,
    })
}

/// Loads a blob unless it is larger than `max`. The zero id is the empty
/// side of an added or deleted file.
pub(crate) fn blob(repo: &gix::Repository, id: &str, max: u64) -> Result<Option<Vec<u8>>> {
    let id = exec::oid(id)?;
    if id.is_null() {
        return Ok(Some(Vec::new()));
    }
    let size = repo.find_header(id).map_err(|_| Error::NotFound)?.size();
    if size > max {
        return Ok(None);
    }
    Ok(Some(
        repo.find_blob(id).map_err(|_| Error::NotFound)?.take_data(),
    ))
}

/// Lines including their `\n`, the tokenisation the line diff uses.
pub(crate) fn split_lines(data: &[u8]) -> Vec<&[u8]> {
    data.split_inclusive(|b| *b == b'\n').collect()
}

/// A changed region: old line indices replaced by new line indices (0-based,
/// half-open).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    pub before: Range<u32>,
    pub after: Range<u32>,
}

pub(crate) fn changes(old: &[u8], new: &[u8]) -> Vec<Change> {
    let input = InternedInput::new(old, new);
    let mut diff = LineDiff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);
    diff.hunks()
        .map(|h| Change {
            before: h.before,
            after: h.after,
        })
        .collect()
}

fn line(kind: LineKind, raw: &[u8], old: u32, new: u32, hash: &str) -> DiffLine {
    let body = raw.strip_suffix(b"\n");
    DiffLine {
        kind,
        old_line: (kind != LineKind::Added).then_some(old),
        new_line: (kind != LineKind::Removed).then_some(new),
        text: lossy(body.unwrap_or(raw)),
        no_newline: body.is_none(),
        line_code: format!("{hash}_{old}_{new}"),
    }
}

fn range_header(start: u32, count: u32) -> String {
    let start = if count == 0 { start } else { start + 1 };
    if count == 1 {
        start.to_string()
    } else {
        format!("{start},{count}")
    }
}

/// Groups changes into hunks with `context` unchanged lines around them,
/// merging hunks whose context would touch, like `git diff -U<context>`.
pub(crate) fn render(
    old: &[&[u8]],
    new: &[&[u8]],
    changes: &[Change],
    context: u32,
    hash: &str,
) -> Vec<Hunk> {
    let mut hunks = Vec::new();
    let mut i = 0;
    while i < changes.len() {
        let mut j = i;
        while j + 1 < changes.len()
            && changes[j + 1].before.start - changes[j].before.end <= 2 * context
        {
            j += 1;
        }
        let (first, last) = (&changes[i], &changes[j]);
        let lead = context.min(first.before.start).min(first.after.start);
        let trail = context
            .min(old.len() as u32 - last.before.end)
            .min(new.len() as u32 - last.after.end);
        let (old_start, new_start) = (first.before.start - lead, first.after.start - lead);
        let (mut o, mut n) = (old_start, new_start);
        let mut lines = Vec::new();
        for change in &changes[i..=j] {
            while o < change.before.start {
                lines.push(line(LineKind::Context, old[o as usize], o + 1, n + 1, hash));
                o += 1;
                n += 1;
            }
            for k in change.before.clone() {
                lines.push(line(LineKind::Removed, old[k as usize], k + 1, n + 1, hash));
            }
            o = change.before.end;
            for k in change.after.clone() {
                lines.push(line(LineKind::Added, new[k as usize], o + 1, k + 1, hash));
            }
            n = change.after.end;
        }
        for _ in 0..trail {
            lines.push(line(LineKind::Context, old[o as usize], o + 1, n + 1, hash));
            o += 1;
            n += 1;
        }
        let (old_lines, new_lines) = (o - old_start, n - new_start);
        hunks.push(Hunk {
            old_start: if old_lines == 0 {
                old_start
            } else {
                old_start + 1
            },
            old_lines,
            new_start: if new_lines == 0 {
                new_start
            } else {
                new_start + 1
            },
            new_lines,
            header: format!(
                "@@ -{} +{} @@",
                range_header(old_start, old_lines),
                range_header(new_start, new_lines)
            ),
            lines,
        });
        i = j + 1;
    }
    hunks
}

fn looks_binary(data: &[u8]) -> bool {
    data[..data.len().min(8000)].contains(&0)
}

fn blob_mode(mode: &str) -> bool {
    matches!(FileStat::mode(mode) & 0o170000, 0o100000 | 0o120000 | 0)
}

/// Budget left for the rest of the diff.
struct Budget {
    lines: usize,
    bytes: usize,
}

fn expand(
    repo: &gix::Repository,
    mut stat: FileStat,
    limits: &DiffLimits,
    budget: Option<&mut Budget>,
) -> Result<FileDiff> {
    let mut file = FileDiff {
        submodule: stat.submodule(),
        too_large: false,
        collapsed: false,
        hunks: Vec::new(),
        stat: stat.clone(),
    };
    if file.submodule || stat.binary || !blob_mode(&stat.old_mode) || !blob_mode(&stat.new_mode) {
        return Ok(file);
    }
    if stat.old_id == stat.new_id {
        // Pure rename, copy or mode change.
        return Ok(file);
    }
    if budget
        .as_ref()
        .is_some_and(|b| b.lines == 0 || b.bytes == 0)
    {
        file.collapsed = true;
        return Ok(file);
    }
    let (Some(old), Some(new)) = (
        blob(repo, &stat.old_id, limits.max_blob_bytes)?,
        blob(repo, &stat.new_id, limits.max_blob_bytes)?,
    ) else {
        file.too_large = true;
        return Ok(file);
    };
    if looks_binary(&old) || looks_binary(&new) {
        stat.binary = true;
        file.stat = stat;
        return Ok(file);
    }
    let changes = changes(&old, &new);
    let (old_lines, new_lines) = (split_lines(&old), split_lines(&new));
    stat.additions = changes.iter().map(|c| c.after.len() as u32).sum();
    stat.deletions = changes.iter().map(|c| c.before.len() as u32).sum();
    let hunks = render(
        &old_lines,
        &new_lines,
        &changes,
        limits.context_lines,
        &stat.file_hash,
    );
    file.stat = stat;
    let lines: usize = hunks.iter().map(|h| h.lines.len()).sum();
    let bytes: usize = hunks
        .iter()
        .flat_map(|h| &h.lines)
        .map(|l| l.text.len() + 1)
        .sum();
    if bytes > limits.max_file_bytes {
        file.too_large = true;
        return Ok(file);
    }
    if let Some(budget) = budget {
        if lines > limits.max_file_lines || lines > budget.lines || bytes > budget.bytes {
            file.collapsed = true;
            if lines > budget.lines || bytes > budget.bytes {
                // Later files are collapsed too, keeping the response bounded.
                (budget.lines, budget.bytes) = (0, 0);
            }
            return Ok(file);
        }
        budget.lines -= lines;
        budget.bytes -= bytes;
    }
    file.hunks = hunks;
    Ok(file)
}

/// The diff of `base..head` with hunks. For a merge request pass the merge
/// base as `base` (GitLab's "compare with merge base"); for one commit pass
/// its first parent. Files over the limits are listed as collapsed or too
/// large instead of failing the request.
pub fn diff(root: &Path, base: &str, head: &str, limits: &DiffLimits) -> Result<Diff> {
    if !limits.valid() {
        return Err(Error::Invalid);
    }
    let (stats, total_files) = scan(root, base, head, &[], true, limits.max_files)?;
    let repo = gix::open(root).map_err(|_| Error::Storage)?;
    let mut budget = Budget {
        lines: limits.max_lines,
        bytes: limits.max_bytes,
    };
    let files = stats
        .into_iter()
        .map(|stat| expand(&repo, stat, limits, Some(&mut budget)))
        .collect::<Result<Vec<_>>>()?;
    Ok(Diff {
        additions: files.iter().map(|f| u64::from(f.stat.additions)).sum(),
        deletions: files.iter().map(|f| u64::from(f.stat.deletions)).sum(),
        overflow: total_files > files.len(),
        total_files,
        files,
    })
}

/// One file of `base..head`, identified by its old and new path (equal unless
/// renamed or copied). Collapsed files are expanded here; only the per-file
/// `max_file_bytes` and `max_blob_bytes` limits apply.
pub fn file_diff(
    root: &Path,
    base: &str,
    head: &str,
    old_path: &str,
    new_path: &str,
    limits: &DiffLimits,
) -> Result<FileDiff> {
    if !limits.valid() || !exec::path_valid(old_path) || !exec::path_valid(new_path) {
        return Err(Error::Invalid);
    }
    let paths: &[&str] = if old_path == new_path {
        &[new_path]
    } else {
        &[old_path, new_path]
    };
    let (stats, _) = scan(root, base, head, paths, true, 16)?;
    let stat = stats
        .into_iter()
        .find(|s| s.old_path == old_path && s.new_path == new_path)
        .ok_or(Error::NotFound)?;
    let repo = gix::open(root).map_err(|_| Error::Storage)?;
    expand(&repo, stat, limits, None)
}

/// The plain `git diff` patch of `base..head`, optionally limited to some
/// paths, for raw downloads and `.diff`/`.patch` views. More than `max_bytes`
/// fails with [`Error::Limit`].
pub fn raw_patch(
    root: &Path,
    base: &str,
    head: &str,
    paths: &[&str],
    max_bytes: usize,
) -> Result<Vec<u8>> {
    exec::oid(base)?;
    exec::oid(head)?;
    if paths.len() > 16 || !paths.iter().all(|p| exec::path_valid(p)) {
        return Err(Error::Invalid);
    }
    let mut cmd = exec::git(root);
    cmd.args([
        "diff-tree",
        "-r",
        "-p",
        "-M",
        RENAME_LIMIT,
        "--full-index",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--diff-algorithm=histogram",
        base,
        head,
        "--",
    ])
    .args(paths);
    exec::success(&mut cmd, max_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hunks(old: &str, new: &str, context: u32) -> Vec<Hunk> {
        let (o, n) = (old.as_bytes(), new.as_bytes());
        render(
            &split_lines(o),
            &split_lines(n),
            &changes(o, n),
            context,
            "h",
        )
    }

    #[test]
    fn file_hash_matches_gitlab() {
        // Digest::SHA1.hexdigest("README.md")
        assert_eq!(
            file_hash("README.md"),
            "8ec9a00bfd09b3190ac6b22251dbb1aa95a0579d"
        );
        assert_eq!(
            line_code("README.md", 3, 4),
            "8ec9a00bfd09b3190ac6b22251dbb1aa95a0579d_3_4"
        );
    }

    #[test]
    fn hunks_follow_git_counters() {
        let (old, new) = ("a\nb\nc\nd\ne\nf\n", "a\nB\nc\nd\ne\nf\nG\n");
        let h = hunks(old, new, 1);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].header, "@@ -1,3 +1,3 @@");
        let codes: Vec<_> = h[0].lines.iter().map(|l| l.line_code.as_str()).collect();
        assert_eq!(codes, ["h_1_1", "h_2_2", "h_3_2", "h_3_3"]);
        assert_eq!(h[0].lines[1].kind, LineKind::Removed);
        assert_eq!(h[0].lines[1].new_line, None);
        assert_eq!(h[0].lines[2].old_line, None);
        assert_eq!(h[1].header, "@@ -6 +6,2 @@");
        assert_eq!(h[1].lines[1].line_code, "h_7_7");
        let merged = hunks(old, new, 3);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].header, "@@ -1,6 +1,7 @@");
        let added = hunks("", "x\ny", 3);
        assert_eq!(added[0].header, "@@ -0,0 +1,2 @@");
        assert!(added[0].lines[1].no_newline);
        assert_eq!(added[0].lines[1].line_code, "h_1_2");
    }
}

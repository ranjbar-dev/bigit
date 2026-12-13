//! Applies diff suggestions as one commit on the source branch.
//!
//! Each [`LineEdit`] replaces the lines `from_line..=to_line` of a file on
//! the branch head. The lines must still read exactly as `expected` (compared
//! without their line terminators); otherwise the batch fails with
//! [`Error::Outdated`] and nothing is written. New lines take the line ending
//! of the first replaced line (CRLF stays CRLF), a file without a final
//! newline keeps it that way, and the file mode is preserved.
//!
//! The result is a [`RefUpdate`] for the source branch; authorize it and
//! apply it with [`crate::merge::update_ref`] exactly like a merge (see the
//! `merge` module docs). Blocking: run it in `spawn_blocking`.
use crate::{
    error::{Error, Result},
    exec,
    merge::{self, Identity, RefUpdate},
};
use gix::objs::tree::EntryKind;
use std::{collections::HashSet, path::Path};

/// Largest file a suggestion can edit.
pub const MAX_FILE: u64 = 1024 * 1024;
/// Most edits in one batch.
pub const MAX_EDITS: usize = 100;
const MAX_LINES: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineEdit {
    /// First replaced line, 1-based.
    pub from_line: u32,
    /// Last replaced line, inclusive.
    pub to_line: u32,
    /// The replaced lines as the suggestion saw them, without terminators.
    pub expected: Vec<String>,
    /// The new lines without terminators; empty deletes the range.
    pub replacement: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdits {
    pub path: String,
    pub edits: Vec<LineEdit>,
}

fn strip(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_suffix(b"\r").unwrap_or(line)
}

fn text_valid(line: &str) -> bool {
    !line.contains(['\n', '\0'])
}

/// Applies the edits of one file to its content.
pub(crate) fn edit(content: &[u8], edits: &[LineEdit]) -> Result<Vec<u8>> {
    let lines = crate::diff::split_lines(content);
    let mut sorted: Vec<&LineEdit> = edits.iter().collect();
    sorted.sort_by_key(|e| e.from_line);
    let mut previous_end = 0u32;
    for e in &sorted {
        let count = (e.to_line as usize + 1).saturating_sub(e.from_line as usize);
        if e.from_line < 1
            || e.to_line < e.from_line
            || e.from_line <= previous_end
            || e.expected.len() != count
            || e.replacement.len() > MAX_LINES
            || !e
                .expected
                .iter()
                .chain(&e.replacement)
                .all(|l| text_valid(l))
        {
            return Err(Error::Invalid);
        }
        if e.to_line as usize > lines.len() {
            return Err(Error::Outdated);
        }
        let current = &lines[e.from_line as usize - 1..e.to_line as usize];
        let matches = current
            .iter()
            .zip(&e.expected)
            .all(|(have, want)| strip(have) == strip(want.as_bytes()));
        if !matches {
            return Err(Error::Outdated);
        }
        previous_end = e.to_line;
    }
    let default_eol: &[u8] = lines
        .first()
        .filter(|l| l.ends_with(b"\r\n"))
        .map_or(b"\n", |_| b"\r\n");
    let mut out = Vec::with_capacity(content.len());
    let mut next = 0usize;
    for e in sorted {
        let start = e.from_line as usize - 1;
        let end = e.to_line as usize;
        for line in &lines[next..start] {
            out.extend_from_slice(line);
        }
        let first = lines[start];
        let eol: &[u8] = if first.ends_with(b"\r\n") {
            b"\r\n"
        } else if first.ends_with(b"\n") {
            b"\n"
        } else {
            default_eol
        };
        let last_unterminated = end == lines.len() && !lines[end - 1].ends_with(b"\n");
        for (i, line) in e.replacement.iter().enumerate() {
            out.extend_from_slice(line.trim_end_matches('\r').as_bytes());
            if !(last_unterminated && i + 1 == e.replacement.len()) {
                out.extend_from_slice(eol);
            }
        }
        next = end;
    }
    for line in &lines[next..] {
        out.extend_from_slice(line);
    }
    Ok(out)
}

/// Applies a batch of suggestions to `branch` at `head_sha` as one commit.
pub fn apply_suggestions(
    root: &Path,
    branch: &str,
    head_sha: &str,
    files: &[FileEdits],
    message_text: &str,
    author: &Identity,
    committer: &Identity,
) -> Result<RefUpdate> {
    let reference = exec::branch(branch)?;
    let head = exec::oid(head_sha)?;
    let message = merge::message(message_text)?;
    let (author, committer) = (author.signature()?, committer.signature()?);
    let total: usize = files.iter().map(|f| f.edits.len()).sum();
    let mut seen = HashSet::new();
    if files.is_empty()
        || total == 0
        || total > MAX_EDITS
        || !files
            .iter()
            .all(|f| exec::path_valid(&f.path) && !f.edits.is_empty() && seen.insert(&f.path))
    {
        return Err(Error::Invalid);
    }
    let repo = gix::open(root).map_err(|_| Error::Storage)?;
    merge::expect(&repo, &reference, head)?;
    let commit = repo.find_commit(head).map_err(|_| Error::NotFound)?;
    let tree = commit.tree().map_err(|_| Error::Storage)?;
    let tree_id = tree.id;
    let mut editor = repo.edit_tree(tree_id).map_err(|_| Error::Storage)?;
    for file in files {
        let entry = tree
            .lookup_entry_by_path(&file.path)
            .map_err(|_| Error::Storage)?
            .ok_or(Error::Outdated)?;
        let kind = entry.mode().kind();
        if !matches!(kind, EntryKind::Blob | EntryKind::BlobExecutable) {
            return Err(Error::Invalid);
        }
        let id = entry.object_id();
        if repo.find_header(id).map_err(|_| Error::Storage)?.size() > MAX_FILE {
            return Err(Error::Limit);
        }
        let content = repo.find_blob(id).map_err(|_| Error::Storage)?.take_data();
        let updated = edit(&content, &file.edits)?;
        let blob = repo
            .write_blob(&updated)
            .map_err(|_| Error::Storage)?
            .detach();
        editor
            .upsert(file.path.as_str(), kind, blob)
            .map_err(|_| Error::Storage)?;
    }
    let new_tree = editor.write().map_err(|_| Error::Storage)?.detach();
    if new_tree == tree_id {
        return Err(Error::Invalid);
    }
    let id = merge::write_commit(
        &repo,
        new_tree,
        vec![head],
        author,
        committer,
        None,
        message,
    )?;
    Ok(RefUpdate {
        ref_name: reference,
        old_sha: head.to_string(),
        new_sha: id.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(from: u32, to: u32, expected: &[&str], replacement: &[&str]) -> LineEdit {
        LineEdit {
            from_line: from,
            to_line: to,
            expected: expected.iter().map(|s| s.to_string()).collect(),
            replacement: replacement.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn edits_keep_line_endings() {
        let out = edit(b"a\r\nb\r\nc", &[e(2, 3, &["b", "c"], &["B", "C", "D"])]).unwrap();
        assert_eq!(out, b"a\r\nB\r\nC\r\nD");
        let out = edit(
            b"a\nb\nc\n",
            &[e(1, 1, &["a"], &[]), e(3, 3, &["c"], &["z"])],
        )
        .unwrap();
        assert_eq!(out, b"b\nz\n");
        assert!(matches!(
            edit(b"a\n", &[e(1, 1, &["x"], &["y"])]),
            Err(Error::Outdated)
        ));
        assert!(matches!(
            edit(b"a\n", &[e(1, 2, &["a", "b"], &["y"])]),
            Err(Error::Outdated)
        ));
        assert!(matches!(
            edit(
                b"a\nb\n",
                &[e(1, 2, &["a", "b"], &["y"]), e(2, 2, &["b"], &[])]
            ),
            Err(Error::Invalid)
        ));
        assert!(matches!(
            edit(b"a\n", &[e(1, 1, &["a"], &["y\nz"])]),
            Err(Error::Invalid)
        ));
    }
}

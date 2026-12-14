//! One error type for the merge request operations (compare, diff, position
//! tracing, mergeability, merge, rebase and suggestions). Every variant maps to
//! one HTTP outcome in the server, see the variant documentation.
use std::io;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// An object, ref or path does not exist (404).
    #[error("not found")]
    NotFound,
    /// An object id, ref name, path, identity or edit failed validation. No
    /// process was started (400).
    #[error("invalid input")]
    Invalid,
    /// A size, count or time budget was exceeded (413 or 422).
    #[error("limit exceeded")]
    Limit,
    /// The ref no longer points at the expected object id: another push or
    /// merge won the race. Nothing was changed (409).
    #[error("ref changed concurrently")]
    Stale,
    /// The lines a suggestion was written against no longer match the file
    /// on the branch (409, "suggestion is not applicable").
    #[error("content changed since the suggestion was made")]
    Outdated,
    /// The merge or rebase stops on conflicting paths. No ref was changed (409
    /// or 422 for the merge widget).
    #[error("merge conflict")]
    Conflict { paths: Vec<String> },
    /// The source is already contained in the target, so there is nothing to
    /// merge (422 in the merge endpoint).
    #[error("nothing to merge")]
    AlreadyMerged,
    /// A fast-forward merge was requested but the target is not an ancestor
    /// of the source: the source needs a rebase first (422).
    #[error("fast-forward not possible")]
    NotFastForward,
    /// The two commits share no history (422).
    #[error("unrelated histories")]
    Unrelated,
    /// A path or branch that must not exist already exists (400 in the commits
    /// API, 409 for wiki pages).
    #[error("already exists")]
    Exists,
    /// The actions leave the tree unchanged, so there is nothing to commit (400).
    #[error("no changes")]
    Unchanged,
    /// A Git process exceeded its deadline and was killed (503).
    #[error("operation timed out")]
    Timeout,
    /// The repository or Git itself failed unexpectedly (500).
    #[error("repository unavailable")]
    Storage,
    #[error("I/O failure")]
    Io(#[from] io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

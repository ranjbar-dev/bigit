//! Mergeability, merge commits, squash, fast-forward and rebase without any
//! working tree.
//!
//! # Two phases: prepare, then an authorized compare-and-swap
//!
//! The `prepare_*` functions and [`rebase`] only create objects (trees through
//! `git merge-tree --write-tree`, commits through gix) in the repository's own
//! object store and return a [`RefUpdate`]. No ref changes, no hooks run.
//! New objects stay unreachable (and invisible to the REST API, which only
//! serves objects reachable from branches and tags) until a ref points at
//! them.
//!
//! A ref only moves through [`update_ref`], which needs an [`Authorized`]
//! value for exactly that update. Pushes are authorized by the pre-receive
//! hook; a merge must not bypass it. The caller contract is:
//!
//! 1. Run the same protected-ref policy the pre-receive check runs
//!    (`refs::hooks::check` with a `HookInput` holding this one update) for the
//!    acting user, with merge semantics for merges: the rule's
//!    `merge_access_level` instead of `push_access_level`, and the merge
//!    request's approvals satisfying `required_approvals` and code-owner
//!    approval. Keep the force-push check (merge, squash and fast-forward
//!    updates always descend from the old target; a rebase rewrites the
//!    source branch and is a force push) and the signed-commit check
//!    (commits created here are not signed, so a target that requires
//!    signed commits rejects them).
//! 2. Only then build [`Authorized::by_caller`] and call [`update_ref`]. It is
//!    an atomic compare-and-swap: when the branch moved since `old_sha` was
//!    read it fails with [`Error::Stale`] and changes nothing.
//! 3. After success run the push bookkeeping exactly as for a push: call
//!    `refs::post_receive` with the same `HookInput` (it records the push,
//!    which enqueues pipelines, MR version updates, webhooks and the
//!    activity feed).
//!
//! All functions are blocking: call them inside `spawn_blocking`.
use crate::{
    compare,
    error::{Error, Result},
    exec,
};
use gix::{ObjectId, bstr::BString};
use std::path::Path;

/// Largest commit message accepted for server-created commits.
pub const MAX_MESSAGE: usize = 1024 * 1024;
/// Most commits one rebase replays.
pub const MAX_REBASE_COMMITS: usize = 1_000;
const MAX_CONFLICTS: usize = 1_000;

/// Name, email and time for the author or committer of a new commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub email: String,
    /// Seconds since the Unix epoch.
    pub time: i64,
    /// UTC offset in minutes, within ±14 hours.
    pub offset_minutes: i32,
}

impl Identity {
    /// An identity stamped with the current time in UTC.
    pub fn now(name: impl Into<String>, email: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            email: email.into(),
            time: time::OffsetDateTime::now_utc().unix_timestamp(),
            offset_minutes: 0,
        }
    }

    pub(crate) fn signature(&self) -> Result<gix::actor::Signature> {
        let field = |s: &str| {
            let s = s.trim();
            !s.is_empty()
                && s.len() <= 255
                && !s.chars().any(|c| c.is_control() || matches!(c, '<' | '>'))
        };
        if !field(&self.name)
            || !field(&self.email)
            || self.email.chars().any(char::is_whitespace)
            || !(-14 * 60..=14 * 60).contains(&self.offset_minutes)
            || !(0..=253_402_300_799).contains(&self.time)
        {
            return Err(Error::Invalid);
        }
        Ok(gix::actor::Signature {
            name: self.name.trim().into(),
            email: self.email.trim().into(),
            time: gix::date::Time {
                seconds: self.time,
                offset: self.offset_minutes * 60,
            },
        })
    }
}

/// A ref change, shaped like the server's `repository::RefUpdate` so it can
/// be passed to the pre- and post-receive logic unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefUpdate {
    /// Full ref name, `refs/heads/<branch>`.
    pub ref_name: String,
    pub old_sha: String,
    pub new_sha: String,
}

/// The caller's statement that it authorized `user_id` for exactly this
/// update with the protected-ref policy (see the module docs). There is no
/// other way to move a ref through this crate.
#[derive(Debug, Clone, Copy)]
pub struct Authorized<'a> {
    user_id: i64,
    update: &'a RefUpdate,
}

impl<'a> Authorized<'a> {
    pub fn by_caller(user_id: i64, update: &'a RefUpdate) -> Self {
        Self { user_id, update }
    }
    pub fn user_id(&self) -> i64 {
        self.user_id
    }
    pub fn update(&self) -> &RefUpdate {
        self.update
    }
}

/// The result of a conflict check of `source` into `target`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mergeability {
    /// `source` is already contained in `target`; there is nothing to merge.
    AlreadyMerged,
    Clean {
        merge_base: String,
        /// Tree of the merge result.
        tree: String,
        /// `target` is an ancestor of `source`.
        fast_forward: bool,
    },
    Conflicted {
        merge_base: String,
        /// Paths with conflicts, at most 1000, in Git's order.
        paths: Vec<String>,
    },
}

impl Mergeability {
    pub fn can_be_merged(&self) -> bool {
        matches!(self, Self::Clean { .. })
    }
    /// The fast-forward merge method needs a rebase first.
    pub fn needs_rebase(&self) -> bool {
        match self {
            Self::Clean { fast_forward, .. } => !fast_forward,
            Self::Conflicted { .. } => true,
            Self::AlreadyMerged => false,
        }
    }
}

/// Runs `git merge-tree --write-tree`. `Ok(Err(paths))` reports conflicts.
fn merge_tree(
    root: &Path,
    base: Option<ObjectId>,
    ours: ObjectId,
    theirs: ObjectId,
) -> Result<std::result::Result<ObjectId, Vec<String>>> {
    let mut cmd = exec::git(root);
    cmd.args([
        "merge-tree",
        "--write-tree",
        "-z",
        "--name-only",
        "--no-messages",
    ]);
    if let Some(base) = base {
        cmd.arg(format!("--merge-base={base}"));
    }
    cmd.args([ours.to_string(), theirs.to_string()]);
    let (status, out) = exec::output(&mut cmd, 4 * 1024 * 1024)?;
    let mut fields = out.split(|b| *b == 0);
    let tree = fields.next().map(exec::parse_oid);
    match status.code() {
        Some(0) => tree.ok_or(Error::Storage)?.map(Ok),
        Some(1) => {
            let mut paths: Vec<String> = Vec::new();
            for field in fields.filter(|f| !f.is_empty()) {
                let path = String::from_utf8_lossy(field).into_owned();
                if paths.last() != Some(&path) && !paths.contains(&path) {
                    paths.push(path);
                }
                if paths.len() >= MAX_CONFLICTS {
                    break;
                }
            }
            Ok(Err(paths))
        }
        _ => Err(Error::NotFound),
    }
}

/// Conflict check of `source_sha` into `target_sha`. Writes the merged tree
/// as an unreachable object; touches no ref and no working tree.
pub fn mergeability(root: &Path, target_sha: &str, source_sha: &str) -> Result<Mergeability> {
    let target = exec::oid(target_sha)?;
    let source = exec::oid(source_sha)?;
    let base = compare::merge_base(root, target_sha, source_sha)?.ok_or(Error::Unrelated)?;
    if base == source_sha {
        return Ok(Mergeability::AlreadyMerged);
    }
    if base == target_sha {
        let repo = open(root)?;
        let tree = repo
            .find_commit(source)
            .map_err(|_| Error::NotFound)?
            .tree_id()
            .map_err(|_| Error::Storage)?;
        return Ok(Mergeability::Clean {
            merge_base: base,
            tree: tree.to_string(),
            fast_forward: true,
        });
    }
    Ok(match merge_tree(root, None, target, source)? {
        Ok(tree) => Mergeability::Clean {
            merge_base: base,
            tree: tree.to_string(),
            fast_forward: false,
        },
        Err(paths) => Mergeability::Conflicted {
            merge_base: base,
            paths,
        },
    })
}

fn open(root: &Path) -> Result<gix::Repository> {
    gix::open(root).map_err(|_| Error::Storage)
}

/// Current target of a branch ref.
pub(crate) fn head(repo: &gix::Repository, reference: &str) -> Result<Option<ObjectId>> {
    Ok(repo
        .try_find_reference(reference)
        .map_err(|_| Error::Storage)?
        .and_then(|r| r.try_id().map(|id| id.detach())))
}

/// Fails with [`Error::Stale`] unless `branch` points at `expected`.
pub(crate) fn expect(repo: &gix::Repository, reference: &str, expected: ObjectId) -> Result<()> {
    match head(repo, reference)? {
        Some(id) if id == expected => Ok(()),
        Some(_) => Err(Error::Stale),
        None => Err(Error::NotFound),
    }
}

pub(crate) fn message(text: &str) -> Result<BString> {
    if text.trim().is_empty() || text.len() > MAX_MESSAGE || text.contains('\0') {
        return Err(Error::Invalid);
    }
    let mut message = BString::from(text);
    if !text.ends_with('\n') {
        message.push(b'\n');
    }
    Ok(message)
}

pub(crate) fn write_commit(
    repo: &gix::Repository,
    tree: ObjectId,
    parents: Vec<ObjectId>,
    author: gix::actor::Signature,
    committer: gix::actor::Signature,
    encoding: Option<BString>,
    message: BString,
) -> Result<ObjectId> {
    let commit = gix::objs::Commit {
        tree,
        parents: parents.into(),
        author,
        committer,
        encoding,
        message,
        extra_headers: Vec::new(),
    };
    Ok(repo
        .write_object(&commit)
        .map_err(|_| Error::Storage)?
        .detach())
}

/// Shared checks for merge, squash and fast-forward.
struct Plan {
    repo: gix::Repository,
    reference: String,
    target: ObjectId,
    source: ObjectId,
    state: Mergeability,
}

fn plan(root: &Path, branch: &str, target_sha: &str, source_sha: &str) -> Result<Plan> {
    let reference = exec::branch(branch)?;
    let target = exec::oid(target_sha)?;
    let source = exec::oid(source_sha)?;
    let repo = open(root)?;
    expect(&repo, &reference, target)?;
    let state = mergeability(root, target_sha, source_sha)?;
    Ok(Plan {
        repo,
        reference,
        target,
        source,
        state,
    })
}

fn clean_tree(state: Mergeability) -> Result<ObjectId> {
    match state {
        Mergeability::AlreadyMerged => Err(Error::AlreadyMerged),
        Mergeability::Conflicted { paths, .. } => Err(Error::Conflict { paths }),
        Mergeability::Clean { tree, .. } => exec::oid(&tree).map_err(|_| Error::Storage),
    }
}

/// Merge commit of `source_sha` into `target_branch` (always a new commit
/// with parents target and source, like `git merge --no-ff`). `target_sha` is
/// the target head the caller read; a moved branch fails with
/// [`Error::Stale`].
pub fn prepare_merge(
    root: &Path,
    target_branch: &str,
    target_sha: &str,
    source_sha: &str,
    message_text: &str,
    author: &Identity,
    committer: &Identity,
) -> Result<RefUpdate> {
    let message = message(message_text)?;
    let (author, committer) = (author.signature()?, committer.signature()?);
    let plan = plan(root, target_branch, target_sha, source_sha)?;
    let tree = clean_tree(plan.state)?;
    let id = write_commit(
        &plan.repo,
        tree,
        vec![plan.target, plan.source],
        author,
        committer,
        None,
        message,
    )?;
    Ok(RefUpdate {
        ref_name: plan.reference,
        old_sha: plan.target.to_string(),
        new_sha: id.to_string(),
    })
}

/// One commit on top of `target_branch` with the merged changes of
/// `source_sha`. The author is caller-supplied (GitLab uses the MR author or
/// the first commit's author), the committer is the merging user.
pub fn prepare_squash(
    root: &Path,
    target_branch: &str,
    target_sha: &str,
    source_sha: &str,
    message_text: &str,
    author: &Identity,
    committer: &Identity,
) -> Result<RefUpdate> {
    let message = message(message_text)?;
    let (author, committer) = (author.signature()?, committer.signature()?);
    let plan = plan(root, target_branch, target_sha, source_sha)?;
    let tree = clean_tree(plan.state)?;
    let id = write_commit(
        &plan.repo,
        tree,
        vec![plan.target],
        author,
        committer,
        None,
        message,
    )?;
    Ok(RefUpdate {
        ref_name: plan.reference,
        old_sha: plan.target.to_string(),
        new_sha: id.to_string(),
    })
}

/// Moves `target_branch` to `source_sha`. Fails with
/// [`Error::NotFastForward`] unless the target is an ancestor of the source.
pub fn prepare_fast_forward(
    root: &Path,
    target_branch: &str,
    target_sha: &str,
    source_sha: &str,
) -> Result<RefUpdate> {
    let plan = plan(root, target_branch, target_sha, source_sha)?;
    match plan.state {
        Mergeability::AlreadyMerged => Err(Error::AlreadyMerged),
        Mergeability::Clean {
            fast_forward: true, ..
        } => Ok(RefUpdate {
            ref_name: plan.reference,
            old_sha: plan.target.to_string(),
            new_sha: plan.source.to_string(),
        }),
        _ => Err(Error::NotFastForward),
    }
}

/// Replays the commits of `source_branch` that are not in `onto_sha` on top
/// of it, like `git rebase` without a working tree: merge commits are
/// dropped, commits whose change is already upstream are skipped, commits
/// that become empty are dropped (commits that were empty are kept), authors
/// and messages are preserved, and `committer` becomes the committer. Commit
/// signatures are not carried over because they no longer match.
///
/// Returns `None` when the source already contains `onto_sha`. A conflict
/// fails with [`Error::Conflict`]; no ref changes either way, the returned
/// update goes through [`update_ref`].
pub fn rebase(
    root: &Path,
    source_branch: &str,
    source_sha: &str,
    onto_sha: &str,
    committer: &Identity,
) -> Result<Option<RefUpdate>> {
    let reference = exec::branch(source_branch)?;
    let source = exec::oid(source_sha)?;
    let onto = exec::oid(onto_sha)?;
    let committer = committer.signature()?;
    let repo = open(root)?;
    expect(&repo, &reference, source)?;
    let base = compare::merge_base(root, onto_sha, source_sha)?.ok_or(Error::Unrelated)?;
    if base == onto_sha {
        return Ok(None);
    }
    let out = exec::success(
        exec::git(root).args([
            "rev-list",
            "--reverse",
            "--topo-order",
            "--no-merges",
            "--right-only",
            "--cherry-pick",
            &format!("--max-count={}", MAX_REBASE_COMMITS + 1),
            &format!("{onto}...{source}"),
            "--",
        ]),
        (MAX_REBASE_COMMITS + 1) * 41,
    )?;
    let ids = out
        .split(|b| *b == b'\n')
        .filter(|s| !s.is_empty())
        .map(exec::parse_oid)
        .collect::<Result<Vec<_>>>()?;
    if ids.len() > MAX_REBASE_COMMITS {
        return Err(Error::Limit);
    }
    let mut current = onto;
    let mut current_tree = tree_of(&repo, onto)?;
    for id in ids {
        let commit = repo.find_commit(id).map_err(|_| Error::NotFound)?;
        let decoded = commit.decode().map_err(|_| Error::Storage)?;
        let parent = decoded.parents().next().ok_or(Error::Storage)?;
        let own_tree = decoded.tree();
        let was_empty = tree_of(&repo, parent)? == own_tree;
        let tree = match merge_tree(root, Some(parent), current, id)? {
            Ok(tree) => tree,
            Err(paths) => return Err(Error::Conflict { paths }),
        };
        if tree == current_tree && !was_empty {
            continue;
        }
        let author = decoded
            .author()
            .and_then(|a| a.to_owned())
            .map_err(|_| Error::Storage)?;
        current = write_commit(
            &repo,
            tree,
            vec![current],
            author,
            committer.clone(),
            decoded.encoding.map(BString::from),
            decoded.message.into(),
        )?;
        current_tree = tree;
    }
    Ok(Some(RefUpdate {
        ref_name: reference,
        old_sha: source.to_string(),
        new_sha: current.to_string(),
    }))
}

fn tree_of(repo: &gix::Repository, commit: ObjectId) -> Result<ObjectId> {
    Ok(repo
        .find_commit(commit)
        .map_err(|_| Error::NotFound)?
        .tree_id()
        .map_err(|_| Error::Storage)?
        .detach())
}

/// Atomically moves a branch from `old_sha` to `new_sha` (`git update-ref`
/// with the old value, which takes the ref lock and compares). Fails with
/// [`Error::Stale`] when the branch no longer points at `old_sha`. Only
/// branches can be updated here and never deleted. See the module docs for
/// what the caller must do before and after.
pub fn update_ref(root: &Path, authorized: &Authorized<'_>) -> Result<()> {
    let update = authorized.update;
    let is_branch = matches!(
        bigit_core::refs::parse(&update.ref_name),
        Some(("branch", _))
    );
    if authorized.user_id < 1
        || !is_branch
        || !bigit_core::refs::oid(&update.old_sha)
        || !bigit_core::refs::oid(&update.new_sha)
        || update.new_sha == bigit_core::refs::ZERO
        || update.old_sha == update.new_sha
    {
        return Err(Error::Invalid);
    }
    let (status, _) = exec::output(
        exec::git(root).args([
            "update-ref",
            "--no-deref",
            &update.ref_name,
            &update.new_sha,
            &update.old_sha,
        ]),
        0,
    )?;
    if status.success() {
        return Ok(());
    }
    let current = head(&open(root)?, &update.ref_name)?;
    let expected = if update.old_sha == bigit_core::refs::ZERO {
        None
    } else {
        Some(exec::oid(&update.old_sha)?)
    };
    if current != expected {
        return Err(Error::Stale);
    }
    Err(Error::Storage)
}

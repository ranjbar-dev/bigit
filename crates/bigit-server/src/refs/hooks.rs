use super::*;
use bigit_git::repo;
use std::{
    collections::HashSet,
    fs,
    path::{Path as FsPath, PathBuf},
    process::{Command, Stdio},
};

const MAX_PUSH: u64 = 2 * 1024 * 1024 * 1024;
const MAX_BLOB: u64 = 100 * 1024 * 1024;

fn input_valid(input: &HookInput) -> bool {
    let mut seen = HashSet::new();
    input.project_id > 0
        && input.user_id > 0
        && (1..=1024).contains(&input.updates.len())
        && input.updates.iter().all(|u| {
            names::oid(&u.old_sha)
                && names::oid(&u.new_sha)
                && u.old_sha != u.new_sha
                && names::parse(&u.ref_name).is_some()
                && seen.insert(&u.ref_name)
        })
}

fn incoming_size(dir: &FsPath, depth: u8) -> Result<u64> {
    if depth > 2 {
        return Err(DENIED);
    }
    let mut size = 0u64;
    for entry in fs::read_dir(dir).map_err(|_| DENIED)? {
        let path = entry.map_err(|_| DENIED)?.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| DENIED)?;
        let bytes = if meta.is_dir() {
            incoming_size(&path, depth + 1)?
        } else if meta.is_file() {
            meta.len()
        } else {
            return Err(DENIED);
        };
        size = size.saturating_add(bytes);
        if size > MAX_PUSH {
            return Err(Status::PAYLOAD_TOO_LARGE);
        }
    }
    Ok(size)
}

fn inspect_quarantine(root: &FsPath, dir: &FsPath) -> Result<()> {
    let objects = root.join("objects").canonicalize().map_err(|_| DENIED)?;
    let actual = dir.canonicalize().map_err(|_| DENIED)?;
    if actual.parent() != Some(objects.as_path())
        || !fs::symlink_metadata(dir).map_err(|_| DENIED)?.is_dir()
        || !actual
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("tmp_objdir-incoming-") || s.starts_with("incoming-"))
    {
        return Err(DENIED);
    }
    incoming_size(&actual, 0)?;
    // No alternate object store here. Inspect every quarantined object,
    // including objects outside the final reachability graph.
    storage::stream(
        repo::command(root).env("GIT_OBJECT_DIRECTORY", dir).args([
            "cat-file",
            "--batch-all-objects",
            "--unordered",
            "--batch-check=%(objecttype) %(objectsize)",
        ]),
        |line| {
            let (kind, size) = line.split_once(' ').ok_or(DENIED)?;
            if kind == "blob" && size.parse::<u64>().map_err(|_| DENIED)? > MAX_BLOB {
                return Err(Status::PAYLOAD_TOO_LARGE);
            }
            Ok(true)
        },
    )
}

#[test]
fn over_limit_compressed_blob_is_rejected_in_quarantine() {
    let temp = tempfile::tempdir().unwrap();
    let root = repo::ensure_at(temp.path(), 1).unwrap();
    let dir = root.join("objects/incoming-large");
    fs::create_dir(&dir).unwrap();
    let file = tempfile::tempfile().unwrap();
    file.set_len(MAX_BLOB + 1).unwrap();
    let output = repo::command(&root)
        .env("GIT_OBJECT_DIRECTORY", &dir)
        .args(["hash-object", "-w", "--stdin"])
        .stdin(file)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(incoming_size(&dir, 0).unwrap() < MAX_BLOB);
    assert_eq!(
        inspect_quarantine(&root, &dir),
        Err(Status::PAYLOAD_TOO_LARGE)
    );
}

fn command(root: &FsPath, quarantine: Option<&FsPath>) -> Command {
    let mut cmd = repo::command(root);
    if let Some(dir) = quarantine {
        cmd.env("GIT_OBJECT_DIRECTORY", dir)
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", root.join("objects"));
    }
    cmd.stderr(Stdio::null()).stdout(Stdio::null());
    cmd
}

/// Which protected-ref rules apply to an update and which commits must be verified.
#[derive(Clone, Debug)]
pub(crate) enum Policy {
    /// A push or a REST ref change: push access level; every new commit is verified.
    Push,
    /// A merge request merge into the target branch: merge access level, the merge
    /// request's valid approvals count toward `required_approvals`, and every commit of
    /// the source (`source_sha` not yet in the target) is verified. The merge or squash
    /// commit BiGit creates is exempt.
    Merge { source_sha: String, approvals: i64 },
    /// A single commit BiGit creates on top of the branch (applied suggestions): push
    /// access level; that commit is exempt from verification.
    ServerCommit,
}

fn inspect_update(
    root: &FsPath,
    quarantine: Option<&FsPath>,
    u: &RefUpdate,
    project: &namespaces::Project,
    rules: &[db::Rule],
    (ai, deploy, policy): (bool, bool, &Policy),
    signed: &tokio::sync::mpsc::Sender<String>,
) -> Result<()> {
    let (kind, name) = names::parse(&u.ref_name).ok_or(BAD)?;
    let branch = kind == "branch";
    let deleting = u.new_sha == ZERO;
    if deleting && branch && name == project.default_branch {
        return Err(DENIED);
    }
    if ai && (!branch || !name.starts_with("ai/")) {
        return Err(DENIED);
    }
    // Server commits may start a new branch (web editor); merges never do.
    let creates = u.old_sha == ZERO && !matches!(policy, Policy::ServerCommit);
    if !matches!(policy, Policy::Push) && (deleting || !branch || creates) {
        return Err(BAD);
    }
    let mut require_signed = false;
    let mut allow_force = true;
    for rule in rules
        .iter()
        .filter(|r| r.kind == kind && names::matches(&r.pattern, name))
    {
        let (level, approvals_met) = match policy {
            Policy::Merge { approvals, .. } => (
                rule.merge_access_level,
                i64::from(rule.required_approvals) <= *approvals,
            ),
            Policy::Push | Policy::ServerCommit => {
                (rule.push_access_level, rule.required_approvals == 0)
            }
        };
        // bigit-bot and deploy keys never write a protected ref (restrictive default:
        // BiGit has no per-rule "allowed deploy keys" list, DECISIONS.md).
        if ai
            || deploy
            || level == 0
            || project.level < level
            || !approvals_met
            || rule.code_owner_approval
            || (deleting && !rule.allow_delete)
        {
            return Err(DENIED);
        }
        require_signed |= rule.require_signed_commits;
        allow_force &= rule.allow_force_push;
    }
    if deleting {
        return Ok(());
    }
    if !allow_force
        && u.old_sha != ZERO
        && (!branch
            || !command(root, quarantine)
                .args(["merge-base", "--is-ancestor", &u.old_sha, &u.new_sha])
                .status()
                .map_err(|_| ERROR)?
                .success())
    {
        return Err(DENIED);
    }
    if require_signed {
        // The commits that become reachable: for a merge the source's own commits, for a
        // server commit everything below it (just its parent's descendants: none).
        let (tip, exempt) = match policy {
            Policy::Push => (u.new_sha.as_str(), None),
            Policy::Merge { source_sha, .. } => (
                source_sha.as_str(),
                (u.new_sha != *source_sha).then_some(u.new_sha.as_str()),
            ),
            Policy::ServerCommit => (u.new_sha.as_str(), Some(u.new_sha.as_str())),
        };
        if !names::oid(tip) {
            return Err(BAD);
        }
        let mut git = command(root, quarantine);
        git.args(["rev-list", &format!("{tip}^{{commit}}")]);
        if u.old_sha != ZERO {
            git.arg(format!("^{}", u.old_sha));
        }
        storage::stream(git.arg("--"), |sha| {
            if !names::oid(sha) {
                return Err(DENIED);
            }
            if Some(sha) != exempt {
                signed.blocking_send(sha.to_owned()).map_err(|_| DENIED)?;
            }
            Ok(true)
        })?;
    }
    Ok(())
}

pub(crate) async fn check(
    pool: &PgPool,
    input: &HookInput,
    quarantine: Option<PathBuf>,
    policy: &Policy,
) -> Result<Vec<db::Rule>> {
    check_as(pool, input, quarantine, policy, None).await
}

/// [`check`] for a push authenticated with the AI job token of agent job `ai_job`.
pub(crate) async fn check_as(
    pool: &PgPool,
    input: &HookInput,
    quarantine: Option<PathBuf>,
    policy: &Policy,
    ai_job: Option<i64>,
) -> Result<Vec<db::Rule>> {
    if !input_valid(input) || (!matches!(policy, Policy::Push) && input.updates.len() != 1) {
        return Err(BAD);
    }
    let id = input.project_id;
    let project = db::access(pool, input.user_id, id, true)
        .await
        .map_err(|_| ERROR)?
        .ok_or(HIDDEN)?;
    let ai = db::ai_bot(pool, input.user_id).await.map_err(|_| ERROR)?;
    if ai {
        // bigit-bot writes only through an AI job token, and only the `ai/` branch of
        // that job's own running write task (docs/AI_AGENTS.md section 4.3): creating or
        // updating it (the task owns the branch, so a re-run may replace it), never
        // deleting it, and never another task's branch, a tag or any other ref.
        let Some(job) = ai_job else {
            return Err(DENIED);
        };
        let Some(own) = bigit_db::ai::push_branch(pool, id, job)
            .await
            .map_err(|_| ERROR)?
        else {
            return Err(DENIED);
        };
        let permitted = |u: &RefUpdate| {
            u.new_sha != ZERO
                && u.ref_name
                    .strip_prefix("refs/heads/")
                    .is_some_and(|b| b.starts_with("ai/") && b == own)
        };
        if !matches!(policy, Policy::Push) || !input.updates.iter().all(permitted) {
            return Err(DENIED);
        }
    }
    let deploy = bigit_db::deploy_keys::is_deploy_bot(pool, input.user_id)
        .await
        .map_err(|_| ERROR)?;
    let rules = db::rules(pool, id, 0, None).await.map_err(|_| ERROR)?;
    let updates = input.updates.clone();
    let dir = quarantine.clone();
    let policy = policy.clone();
    // Keep memory bounded even when a signed branch is created from a large history.
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let checks = storage::run(move || {
        let root = storage::root(id)?;
        if let Some(path) = dir.as_deref() {
            inspect_quarantine(&root, path)?;
        }
        for update in updates {
            inspect_update(
                &root,
                dir.as_deref(),
                &update,
                &project,
                &rules,
                (ai, deploy, &policy),
                &tx,
            )?;
        }
        Ok(rules)
    });
    let verify = async {
        while let Some(sha) = rx.recv().await {
            if !crate::signatures::verified(pool, id, &sha, quarantine.as_deref()).await {
                return Err(DENIED);
            }
        }
        Ok(())
    };
    let (rules, ()) = tokio::try_join!(checks, verify)?;
    Ok(rules)
}

/// The pre-receive check for a push without an AI job identity (tests; the Git
/// transport always passes the identity it authenticated).
#[cfg(test)]
pub(crate) async fn pre_receive(
    pool: &PgPool,
    input: &HookInput,
    quarantine: Option<PathBuf>,
) -> HookResult {
    pre_receive_as(pool, input, quarantine, None).await
}

/// [`pre_receive`] for a push authenticated with the AI job token of agent job `ai_job`.
#[cfg(any(unix, test))]
pub(crate) async fn pre_receive_as(
    pool: &PgPool,
    input: &HookInput,
    quarantine: Option<PathBuf>,
    ai_job: Option<i64>,
) -> HookResult {
    let outcome = check_as(pool, input, quarantine, &Policy::Push, ai_job).await;
    let message = match outcome {
        Ok(_) => "Push allowed",
        Err(Status::PAYLOAD_TOO_LARGE) => {
            "Push exceeds 2 GiB or contains a file over 100 MiB. Use Git LFS for large files."
        }
        Err(DENIED) => "Protected ref or commit verification policy rejected this push",
        Err(_) => "Cannot authorize this push",
    };
    HookResult {
        allowed: outcome.is_ok(),
        message: message.into(),
    }
}

pub(crate) async fn post_receive(pool: &PgPool, input: &HookInput) -> HookResult {
    let allowed = input_valid(input)
        && match serde_json::to_value(&input.updates) {
            Ok(data) => db::pushed(pool, input.project_id, input.user_id, data)
                .await
                .is_ok(),
            Err(_) => false,
        };
    if allowed {
        // The refs already moved: merge request bookkeeping must not fail the push.
        crate::merge_requests::refresh::pushed(pool, input).await;
        // Pipelines are queued here and created off the push path.
        crate::ci::create::pushed(pool, input).await;
        // Push webhooks and code search indexing.
        crate::webhooks::pushed(pool, input).await;
        crate::search::pushed(pool, input).await;
        crate::mirrors::pushed(pool, input.project_id).await;
    }
    HookResult {
        allowed,
        message: if allowed {
            "Push recorded"
        } else {
            "Failed to record push"
        }
        .into(),
    }
}

/// Refs the server moved itself (pull mirrors, imports): the bookkeeping of a push as
/// `user`, with pipelines only when `pipelines` (the mirror's "trigger builds").
pub(crate) async fn mirrored(pool: &PgPool, input: &HookInput, pipelines: bool) -> bool {
    let recorded = input_valid(input)
        && match serde_json::to_value(&input.updates) {
            Ok(data) => db::pushed(pool, input.project_id, input.user_id, data)
                .await
                .is_ok(),
            Err(_) => false,
        };
    if recorded {
        crate::merge_requests::refresh::pushed(pool, input).await;
        if pipelines {
            crate::ci::create::pushed(pool, input).await;
        }
        crate::webhooks::pushed(pool, input).await;
        crate::search::pushed(pool, input).await;
        crate::mirrors::pushed(pool, input.project_id).await;
    }
    recorded
}

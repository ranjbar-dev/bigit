//! Pure rules for merge requests: the permission matrix, draft titles, merge method and
//! squash resolution, the mergeability checks, commit message templates and the text of
//! system notes. Behaviour follows GitLab CE (merge request policies, `MergeRequest#draft?`,
//! `MergeRequests::Mergeability` checks, the default merge commit template), re-implemented
//! from the documented behaviour.
use crate::issues::escape_markdown;

/// Reviewers per merge request (assignees use `issues::ASSIGNEES_MAX`).
pub const REVIEWERS_MAX: usize = 20;
/// Commits whose messages are scanned for closing patterns per version (one page).
pub const CLOSING_COMMITS_MAX: usize = 100;
/// Commits listed in an "added commits" system note.
pub const NOTE_COMMITS_MAX: usize = 20;
/// Suggestion notes applied in one batch.
pub const SUGGESTION_BATCH_MAX: usize = 100;

// ---------------------------------------------------------------------------------------
// Permissions. `level` is the effective access level (0 for a signed-in non-member).

/// Merge requests show code: Reporter+ members, or any signed-in user on an internal
/// project (the same rule as reading the repository).
pub fn can_read(level: i16, internal: bool) -> bool {
    level >= 20 || internal
}

/// Opening a merge request needs push access to the project (Developer+).
pub fn can_create(level: i16) -> bool {
    level >= 30
}

/// Title, description, draft status, target branch, close and reopen: the author or
/// Developer+.
pub fn can_update(level: i16, author: bool) -> bool {
    (author && level >= 20) || level >= 30
}

/// Labels, assignees, reviewers and milestone: Developer+.
pub fn can_admin(level: i16) -> bool {
    level >= 30
}

/// Resolving threads: the merge request author or Developer+.
pub fn can_resolve(level: i16, author: bool) -> bool {
    can_update(level, author)
}

/// Approving: Developer+ other than the author (authors cannot approve their own work).
pub fn can_approve(level: i16, author: bool) -> bool {
    level >= 30 && !author
}

/// Merging into a branch: with no matching protection rule Developer+; otherwise every
/// matching rule's merge level must be met (0 means nobody).
pub fn can_merge(level: i16, merge_levels: &[i16]) -> bool {
    if merge_levels.is_empty() {
        level >= 30
    } else {
        merge_levels.iter().all(|&m| m > 0 && level >= m)
    }
}

// ---------------------------------------------------------------------------------------
// Draft titles (GitLab: `[Draft]`, `(Draft)` or `Draft:` at the start, any case).

fn draft_prefix_len(title: &str) -> Option<usize> {
    let lower = title.to_ascii_lowercase();
    ["[draft]", "(draft)", "draft:"]
        .iter()
        .find(|p| lower.starts_with(*p))
        .map(|p| p.len())
}

pub fn is_draft(title: &str) -> bool {
    draft_prefix_len(title.trim_start()).is_some()
}

/// The title without any draft prefixes.
pub fn ready_title(title: &str) -> String {
    let mut rest = title.trim_start();
    while let Some(n) = draft_prefix_len(rest) {
        rest = rest[n..].trim_start();
    }
    rest.to_owned()
}

/// `Draft: <title>` (or the title unchanged when it already is a draft).
pub fn draft_title(title: &str) -> String {
    if is_draft(title) {
        title.to_owned()
    } else {
        format!("Draft: {}", title.trim_start())
    }
}

// ---------------------------------------------------------------------------------------
// Merge methods.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// A merge commit with the target and the source (or the squash commit) as parents.
    MergeCommit,
    /// One commit on top of the target with all changes.
    Squash,
    /// The target moves to the source head; the source must contain the target.
    FastForward,
}

/// Resolve the project's merge method (`merge`, `squash`, `ff`), its squash option
/// (`never`, `always`, `default_on`, `default_off`) and the requested squash flag.
/// Returns the method and whether the source commits are squashed first.
pub fn method(merge_method: &str, squash_option: &str, requested: bool) -> (Method, bool) {
    let squash = match squash_option {
        "never" => false,
        "always" => true,
        _ => requested,
    };
    match merge_method {
        "squash" => (Method::Squash, true),
        "ff" if squash => (Method::Squash, true),
        "ff" => (Method::FastForward, false),
        _ if squash => (Method::Squash, true),
        _ => (Method::MergeCommit, false),
    }
}

/// Whether the method requires the source to contain the target.
pub fn ff_only(merge_method: &str) -> bool {
    merge_method == "ff"
}

// ---------------------------------------------------------------------------------------
// Mergeability.

/// What is known about a merge request when checking whether it can be merged.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub open: bool,
    pub draft: bool,
    /// The source or target branch no longer exists.
    pub branch_missing: bool,
    /// The source has nothing that the target lacks.
    pub already_merged: bool,
    pub conflicts: bool,
    /// The target is an ancestor of the source.
    pub fast_forward: bool,
    /// The project's merge method needs a fast-forward.
    pub ff_only: bool,
    pub require_resolved: bool,
    pub unresolved_threads: i64,
    pub approvals_required: i64,
    pub approvals_given: i64,
    /// A matching protection rule requires code-owner approval (not supported: always
    /// fails, see DECISIONS).
    pub code_owner_required: bool,
    /// The project requires a successful pipeline (`only_merge_if_pipeline_succeeds`).
    pub pipeline_required: bool,
    /// The newest pipeline of the head commit succeeded.
    pub pipeline_succeeded: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub name: &'static str,
    /// `success`, `failed` or `inactive`.
    pub status: &'static str,
    pub message: &'static str,
}

fn check(name: &'static str, ok: bool, active: bool, message: &'static str) -> Check {
    Check {
        name,
        status: if !active {
            "inactive"
        } else if ok {
            "success"
        } else {
            "failed"
        },
        message,
    }
}

/// The ordered checks shown in the merge widget (GitLab's identifiers).
pub fn checks(f: &Facts) -> Vec<Check> {
    vec![
        check("not_open", f.open, true, "Merge request must be open"),
        check(
            "draft_status",
            !f.draft,
            true,
            "Merge request must not be a draft",
        ),
        check(
            "commits_status",
            !f.branch_missing && !f.already_merged,
            true,
            "Source branch must exist and contain changes",
        ),
        check(
            "conflict",
            !f.conflicts,
            !f.branch_missing,
            "Merge conflicts must be resolved",
        ),
        check(
            "need_rebase",
            f.fast_forward,
            f.ff_only && !f.branch_missing,
            "Source branch must be rebased onto the target branch",
        ),
        check(
            "discussions_not_resolved",
            f.unresolved_threads == 0,
            f.require_resolved,
            "All threads must be resolved",
        ),
        check(
            "not_approved",
            f.approvals_given >= f.approvals_required,
            f.approvals_required > 0,
            "All required approvals must be given",
        ),
        check(
            "ci_must_pass",
            f.pipeline_succeeded,
            f.pipeline_required,
            "Pipeline must succeed",
        ),
        check(
            "code_owner_approval",
            false,
            f.code_owner_required,
            "Code owner approval is required and cannot be given yet",
        ),
    ]
}

/// Whether a head pipeline in `status` satisfies "Pipelines must succeed" (GitLab's
/// `mergeable_ci_state?`): it succeeded (warnings included), or it was skipped and the
/// project counts skipped pipelines as successful. "Merge when pipeline succeeds" merges
/// on the same condition.
pub fn pipeline_passes(status: &str, allow_skipped: bool) -> bool {
    status == "success" || (allow_skipped && status == "skipped")
}

pub fn mergeable(checks: &[Check]) -> bool {
    checks.iter().all(|c| c.status != "failed")
}

// ---------------------------------------------------------------------------------------
// Messages.

/// GitLab's default merge commit message.
pub fn merge_commit_message(
    source: &str,
    target: &str,
    title: &str,
    closes: &[String],
    reference: &str,
) -> String {
    let mut message = format!("Merge branch '{source}' into '{target}'\n\n{title}\n\n");
    if !closes.is_empty() {
        message.push_str(&format!("Closes {}\n\n", closes.join(", ")));
    }
    message.push_str(&format!("See merge request {reference}"));
    message
}

/// "Apply 2 suggestion(s) to 1 file(s)" (GitLab's default suggestion commit message).
pub fn suggestion_commit_message(suggestions: usize, files: usize) -> String {
    format!("Apply {suggestions} suggestion(s) to {files} file(s)")
}

// ---------------------------------------------------------------------------------------
// System notes.

/// "added 2 commits" with a list of the newest commits (`sha` and title).
pub fn commits_note(total: u64, listed: &[(String, String)]) -> String {
    let noun = if total == 1 { "commit" } else { "commits" };
    let mut note = format!("added {total} {noun}");
    if !listed.is_empty() {
        note.push_str("\n\n");
        for (sha, title) in listed {
            let short = sha.get(..8).unwrap_or(sha);
            note.push_str(&format!("* {short} - {}\n", escape_markdown(title)));
        }
        if total > listed.len() as u64 {
            note.push_str(&format!(
                "* and {} more\n",
                total.saturating_sub(listed.len() as u64)
            ));
        }
    }
    note.trim_end().to_owned()
}

pub fn draft_note(draft: bool) -> &'static str {
    if draft {
        "marked this merge request as **draft**"
    } else {
        "marked this merge request as **ready**"
    }
}

pub fn target_branch_note(old: &str, new: &str) -> String {
    format!(
        "changed target branch from `{}` to `{}`",
        old.replace('`', ""),
        new.replace('`', "")
    )
}

fn mentions(names: &[&str]) -> String {
    let refs: Vec<String> = names.iter().map(|n| format!("@{n}")).collect();
    match refs.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// "requested review from @a and removed review request for @b"
pub fn reviewers_note(added: &[&str], removed: &[&str]) -> Option<String> {
    let mut parts = Vec::new();
    if !added.is_empty() {
        parts.push(format!("requested review from {}", mentions(added)));
    }
    if !removed.is_empty() {
        parts.push(format!("removed review request for {}", mentions(removed)));
    }
    (!parts.is_empty()).then(|| parts.join(" and "))
}

pub const APPROVED_NOTE: &str = "approved this merge request";
pub const UNAPPROVED_NOTE: &str = "unapproved this merge request";
pub const MERGED_NOTE: &str = "merged";
pub const MERGED_MANUALLY_NOTE: &str = "merged manually";
pub const FORCE_PUSH_NOTE: &str = "force-pushed the source branch";

/// "applied 2 suggestions"
pub fn suggestions_note(count: usize) -> String {
    if count == 1 {
        "applied 1 suggestion".into()
    } else {
        format!("applied {count} suggestions")
    }
}

/// "closed via merge request !4" or across projects "closed via merge request g/p!4".
pub fn closed_via_note(path: Option<&str>, iid: i64) -> String {
    format!("closed via merge request {}!{iid}", path.unwrap_or(""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipped_pipelines_pass_only_when_allowed() {
        assert!(pipeline_passes("success", false));
        assert!(!pipeline_passes("skipped", false));
        assert!(pipeline_passes("skipped", true));
        for status in ["failed", "canceled", "running", "manual", "pending"] {
            assert!(!pipeline_passes(status, true), "{status}");
        }
    }

    #[test]
    fn permission_matrix() {
        for level in [0, 10, 20, 30, 40, 50] {
            assert_eq!(can_read(level, false), level >= 20);
            assert!(can_read(level, true));
            assert_eq!(can_create(level), level >= 30);
            assert_eq!(can_admin(level), level >= 30);
            assert_eq!(can_update(level, false), level >= 30);
            assert_eq!(can_update(level, true), level >= 20);
            assert_eq!(can_approve(level, false), level >= 30);
            assert!(!can_approve(level, true));
        }
        assert!(can_merge(30, &[]));
        assert!(!can_merge(20, &[]));
        assert!(!can_merge(30, &[40]));
        assert!(can_merge(40, &[40, 30]));
        assert!(!can_merge(50, &[0]));
    }

    #[test]
    fn draft_titles() {
        for t in [
            "Draft: x",
            "draft:x",
            "[Draft] x",
            "(DRAFT) x",
            "  Draft: x",
        ] {
            assert!(is_draft(t), "{t}");
            assert_eq!(ready_title(t), "x");
        }
        assert!(!is_draft("Drafting x") && !is_draft("x Draft:"));
        assert_eq!(ready_title("Draft: [Draft] x"), "x");
        assert_eq!(draft_title("x"), "Draft: x");
        assert_eq!(draft_title("Draft: x"), "Draft: x");
    }

    #[test]
    fn methods() {
        assert_eq!(
            method("merge", "default_off", false),
            (Method::MergeCommit, false)
        );
        assert_eq!(method("merge", "default_off", true), (Method::Squash, true));
        assert_eq!(method("merge", "never", true), (Method::MergeCommit, false));
        assert_eq!(method("merge", "always", false), (Method::Squash, true));
        assert_eq!(method("squash", "never", false), (Method::Squash, true));
        assert_eq!(
            method("ff", "default_off", false),
            (Method::FastForward, false)
        );
        assert_eq!(method("ff", "default_off", true), (Method::Squash, true));
    }

    #[test]
    fn mergeability_checks() {
        let ready = Facts {
            open: true,
            fast_forward: true,
            ..Facts::default()
        };
        assert!(mergeable(&checks(&ready)));
        let blocked = Facts {
            draft: true,
            conflicts: true,
            require_resolved: true,
            unresolved_threads: 1,
            approvals_required: 2,
            approvals_given: 1,
            ..ready.clone()
        };
        let failed: Vec<&str> = checks(&blocked)
            .into_iter()
            .filter(|c| c.status == "failed")
            .map(|c| c.name)
            .collect();
        assert_eq!(
            failed,
            [
                "draft_status",
                "conflict",
                "discussions_not_resolved",
                "not_approved"
            ]
        );
        let ff = Facts {
            ff_only: true,
            fast_forward: false,
            ..ready.clone()
        };
        assert!(!mergeable(&checks(&ff)));
        let owners = Facts {
            code_owner_required: true,
            ..ready
        };
        assert!(!mergeable(&checks(&owners)));
    }

    #[test]
    fn messages() {
        assert_eq!(
            merge_commit_message("feat", "main", "Add x", &["#1".into()], "g/p!3"),
            "Merge branch 'feat' into 'main'\n\nAdd x\n\nCloses #1\n\nSee merge request g/p!3"
        );
        assert_eq!(
            commits_note(3, &[("0123456789abcdef".into(), "Fix *it*".into())]),
            "added 3 commits\n\n* 01234567 - Fix \\*it\\*\n* and 2 more"
        );
        assert_eq!(commits_note(1, &[]), "added 1 commit");
        assert_eq!(
            reviewers_note(&["a", "b"], &["c"]).unwrap(),
            "requested review from @a and @b and removed review request for @c"
        );
        assert_eq!(
            closed_via_note(Some("g/p"), 2),
            "closed via merge request g/p!2"
        );
        assert_eq!(
            suggestion_commit_message(2, 1),
            "Apply 2 suggestion(s) to 1 file(s)"
        );
    }
}

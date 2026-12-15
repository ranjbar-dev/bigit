//! Evaluation of `rules` (`if`, `changes`, `exists`) and `only`/`except` ref policies.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::config::{RefPolicy, Rule};
use crate::expr::Pattern;
use crate::glob::{self, Glob};
use crate::predefined::PipelineSource;
use crate::vars::{Scope, expand_existing};

/// Repository facts that `rules:changes` and `rules:exists` need. Implemented by the
/// server (synchronously; call the planner from `spawn_blocking`).
pub trait RepoQuery {
    /// Paths changed by the pipeline.
    ///
    /// `compare_to` is the (variable-expanded) `rules:changes:compare_to` ref, when set.
    /// Return `Ok(None)` when there is no change information (a new branch, a web, schedule
    /// or API pipeline): GitLab then treats `changes` as satisfied. Return `Err` when
    /// `compare_to` is not a valid ref; the message is shown to the user.
    fn changed_paths(&self, compare_to: Option<&str>) -> Result<Option<Cow<'_, [String]>>, String>;

    /// Whether a file matching `glob` exists at the pipeline's commit. Implementations
    /// usually call [`glob::exists_in`] on the sorted list of tracked files.
    fn file_exists(&self, glob: &Glob) -> bool;
}

/// A [`RepoQuery`] over in-memory data.
#[derive(Clone, Debug, Default)]
pub struct StaticRepo {
    /// Paths changed by the pipeline (`None`: unknown).
    pub changed: Option<Vec<String>>,
    /// Paths changed relative to each `compare_to` ref.
    pub compare_to: HashMap<String, Vec<String>>,
    /// Every tracked file at the commit (kept sorted).
    files: Vec<String>,
}

impl StaticRepo {
    /// A repository with the given changed paths and files.
    pub fn new(changed: Option<Vec<String>>, mut files: Vec<String>) -> Self {
        files.sort_unstable();
        StaticRepo {
            changed,
            compare_to: HashMap::new(),
            files,
        }
    }
}

impl RepoQuery for StaticRepo {
    fn changed_paths(&self, compare_to: Option<&str>) -> Result<Option<Cow<'_, [String]>>, String> {
        match compare_to {
            None => Ok(self.changed.as_deref().map(Cow::Borrowed)),
            Some(r) => self
                .compare_to
                .get(r)
                .map(|v| Some(Cow::Borrowed(v.as_slice())))
                .ok_or_else(|| "rules:changes:compare_to is not a valid ref".to_owned()),
        }
    }

    fn file_exists(&self, glob: &Glob) -> bool {
        glob::exists_in(&self.files, glob)
    }
}

fn compile_globs(patterns: &[String], scope: &Scope<'_>) -> Vec<Glob> {
    patterns
        .iter()
        .filter_map(|p| Glob::new(&expand_existing(p, scope)).ok())
        .collect()
}

/// Whether every clause of `rule` is satisfied.
pub(crate) fn rule_matches(
    rule: &Rule,
    scope: &Scope<'_>,
    repo: &dyn RepoQuery,
) -> Result<bool, String> {
    if let Some(e) = &rule.if_expr
        && !e.evaluate(scope)
    {
        return Ok(false);
    }
    if let Some(ch) = &rule.changes {
        let compare_to = ch.compare_to.as_ref().map(|c| expand_existing(c, scope));
        match repo.changed_paths(compare_to.as_deref())? {
            None => {}
            Some(paths) => {
                let globs = compile_globs(&ch.paths, scope);
                if !glob::any_match(&globs, &paths) {
                    return Ok(false);
                }
            }
        }
    }
    if let Some(ex) = &rule.exists {
        let globs = compile_globs(ex, scope);
        if !globs.iter().any(|g| repo.file_exists(g)) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The first matching rule, if any.
pub(crate) fn first_match<'r>(
    rules: &'r [Rule],
    scope: &Scope<'_>,
    repo: &dyn RepoQuery,
) -> Result<Option<&'r Rule>, String> {
    for r in rules {
        if rule_matches(r, scope, repo)? {
            return Ok(Some(r));
        }
    }
    Ok(None)
}

/// What `only`/`except` patterns are matched against.
#[derive(Clone, Copy, Debug)]
pub struct RefContext<'a> {
    /// Pipeline source.
    pub source: PipelineSource,
    /// Branch or tag name.
    pub ref_name: &'a str,
    /// Tag pipeline.
    pub is_tag: bool,
    /// Full path of the project.
    pub project_path: &'a str,
}

fn pluralize(word: &str) -> String {
    if word.ends_with("sh") || word.ends_with('s') || word.ends_with('x') {
        format!("{word}es")
    } else {
        format!("{word}s")
    }
}

/// Whether a ref policy matches (GitLab's `Gitlab::Ci::Build::Policy::Refs`).
pub(crate) fn refs_match(policy: &RefPolicy, ctx: &RefContext<'_>) -> bool {
    let mr = ctx.source == PipelineSource::MergeRequestEvent;
    let branch = !ctx.is_tag && !mr;
    let tag = ctx.is_tag && !mr;
    let source = ctx.source.as_str();
    let source = source.strip_suffix("_event").unwrap_or(source);
    policy.refs.iter().any(|entry| {
        let (pattern, path) = match entry.split_once('@') {
            Some((p, path)) => (p, Some(path)),
            None => (entry.as_str(), None),
        };
        if path.is_some_and(|p| p != ctx.project_path) {
            return false;
        }
        if (tag && pattern == "tags") || (branch && pattern == "branches") {
            return true;
        }
        if pattern == source || pluralize(source) == pattern {
            return true;
        }
        if !(branch || tag) {
            return false;
        }
        if Pattern::is_literal(pattern) {
            Pattern::parse_literal(pattern).is_ok_and(|p| p.is_match(ctx.ref_name))
        } else {
            pattern == ctx.ref_name
        }
    })
}

/// `only:changes` / `except:changes`: satisfied without change information (GitLab).
fn policy_changes(
    policy: &RefPolicy,
    scope: &Scope<'_>,
    repo: &dyn RepoQuery,
) -> Result<bool, String> {
    Ok(match repo.changed_paths(None)? {
        None => true,
        Some(paths) => glob::any_match(&compile_globs(&policy.changes, scope), &paths),
    })
}

/// Whether `only` lets the job in: every kind that is given must match.
pub(crate) fn only_matches(
    policy: &RefPolicy,
    ctx: &RefContext<'_>,
    scope: &Scope<'_>,
    repo: &dyn RepoQuery,
) -> Result<bool, String> {
    if policy.variables.is_empty() && policy.changes.is_empty() {
        return Ok(refs_match(policy, ctx));
    }
    Ok((policy.refs.is_empty() || refs_match(policy, ctx))
        && (policy.variables.is_empty() || policy.variables.iter().any(|e| e.evaluate(scope)))
        && (policy.changes.is_empty() || policy_changes(policy, scope, repo)?))
}

/// Whether `except` keeps the job out: any kind that is given may match.
pub(crate) fn except_matches(
    policy: &RefPolicy,
    ctx: &RefContext<'_>,
    scope: &Scope<'_>,
    repo: &dyn RepoQuery,
) -> Result<bool, String> {
    Ok(refs_match(policy, ctx)
        || policy.variables.iter().any(|e| e.evaluate(scope))
        || (!policy.changes.is_empty() && policy_changes(policy, scope, repo)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pol(refs: &[&str]) -> RefPolicy {
        RefPolicy {
            refs: refs.iter().map(|s| (*s).to_owned()).collect(),
            ..RefPolicy::default()
        }
    }

    fn ctx(source: PipelineSource, r: &'static str, is_tag: bool) -> RefContext<'static> {
        RefContext {
            source,
            ref_name: r,
            is_tag,
            project_path: "team/api",
        }
    }

    #[test]
    fn refs_table() {
        use PipelineSource::*;
        let cases: &[(&[&str], RefContext<'static>, bool)] = &[
            (&["branches"], ctx(Push, "main", false), true),
            (&["branches"], ctx(Push, "v1", true), false),
            (&["tags"], ctx(Push, "v1", true), true),
            (&["tags"], ctx(Push, "main", false), false),
            (&["main"], ctx(Push, "main", false), true),
            (&["main"], ctx(Push, "dev", false), false),
            (&["/^release-.*$/"], ctx(Push, "release-1", false), true),
            (&["/^release-.*$/"], ctx(Push, "main", false), false),
            (
                &["merge_requests"],
                ctx(MergeRequestEvent, "feature", false),
                true,
            ),
            (
                &["branches"],
                ctx(MergeRequestEvent, "feature", false),
                false,
            ),
            (
                &["feature"],
                ctx(MergeRequestEvent, "feature", false),
                false,
            ),
            (&["pushes"], ctx(Push, "main", false), true),
            (&["schedules"], ctx(Schedule, "main", false), true),
            (&["web"], ctx(Web, "main", false), true),
            (&["api"], ctx(Api, "main", false), true),
            (&["triggers"], ctx(Trigger, "main", false), true),
            (&["main@team/api"], ctx(Push, "main", false), true),
            (&["main@other/api"], ctx(Push, "main", false), false),
        ];
        for (refs, c, want) in cases {
            assert_eq!(refs_match(&pol(refs), c), *want, "{refs:?} {c:?}");
        }
    }
}

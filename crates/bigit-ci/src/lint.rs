//! The CI lint (library side of `POST /projects/:id/ci/lint`).

use serde::{Deserialize, Serialize};

use crate::config::{Config, ParseOptions, When};
use crate::diag::Diagnostic;
use crate::include::{IncludeResolver, IncludeSummary};
use crate::yaml::to_yaml;

/// A job summary in the lint response (GitLab's lint `jobs` shape).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LintJob {
    /// Name (after `parallel` expansion).
    pub name: String,
    /// Stage.
    pub stage: String,
    /// `before_script`.
    pub before_script: Vec<String>,
    /// `script`.
    pub script: Vec<String>,
    /// `after_script`.
    pub after_script: Vec<String>,
    /// `tags`.
    pub tag_list: Vec<String>,
    /// `environment:name`.
    pub environment: Option<String>,
    /// `when` (before rules).
    pub when: When,
    /// `allow_failure`.
    pub allow_failure: bool,
    /// `needs` job names (`None`: stage scheduling).
    pub needs: Option<Vec<String>>,
    /// `only:refs`.
    pub only: Option<Vec<String>>,
    /// `except:refs`.
    pub except: Option<Vec<String>>,
    /// Whether the job has `rules`.
    pub has_rules: bool,
}

/// The lint result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LintResult {
    /// No errors.
    pub valid: bool,
    /// Errors.
    pub errors: Vec<Diagnostic>,
    /// Warnings.
    pub warnings: Vec<Diagnostic>,
    /// The configuration after `include` and `extends`, as YAML.
    pub merged_yaml: Option<String>,
    /// Included files.
    pub includes: Vec<IncludeSummary>,
    /// Jobs (empty when invalid).
    pub jobs: Vec<LintJob>,
}

/// Lints a configuration. Never panics; hostile input is bounded by [`crate::limits`].
pub fn lint(source: &str, resolver: &dyn IncludeResolver, opts: &ParseOptions) -> LintResult {
    match Config::load(source, resolver, opts) {
        Ok(cfg) => LintResult {
            valid: true,
            errors: Vec::new(),
            warnings: cfg.warnings.clone(),
            merged_yaml: Some(to_yaml(&cfg.merged)),
            includes: cfg.includes.clone(),
            jobs: cfg
                .jobs
                .iter()
                .map(|j| LintJob {
                    name: j.name.clone(),
                    stage: j.stage.clone(),
                    before_script: j.before_script.clone(),
                    script: j.script.clone(),
                    after_script: j.after_script.clone(),
                    tag_list: j.tags.clone(),
                    environment: j.environment.clone(),
                    when: j.when,
                    allow_failure: j.allow_failure,
                    needs: j
                        .needs
                        .as_ref()
                        .map(|n| n.iter().map(|x| x.job.clone()).collect()),
                    only: j.only.as_ref().map(|o| o.refs.clone()),
                    except: j.except.as_ref().map(|o| o.refs.clone()),
                    has_rules: j.rules.is_some(),
                })
                .collect(),
        },
        Err(e) => LintResult {
            valid: false,
            errors: e.errors,
            warnings: e.warnings,
            merged_yaml: e.merged.as_ref().map(to_yaml),
            includes: e.includes,
            jobs: Vec::new(),
        },
    }
}

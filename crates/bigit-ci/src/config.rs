//! The typed `.bigit-ci.yml` model and its validation (CI_SPEC §2).
//!
//! [`Config::load`] runs the whole front end: YAML loading with limits, `include`,
//! `extends`, `default`, typed validation of every keyword, `parallel`/`matrix` expansion
//! and the static checks on `needs`/`dependencies` (unknown jobs, stage order, cycles).

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::diag::{Diagnostic, Diags, Path};
use crate::duration::parse_duration;
use crate::expr::{Expression, Pattern};
use crate::glob::Glob;
use crate::include::{self, IncludeResolver, IncludeState, IncludeSummary};
use crate::limits::{
    MAX_CACHE_KEY_FILES, MAX_CACHES, MAX_CONFIG_BYTES, MAX_JOBS, MAX_MATRIX_JOBS, MAX_NAME_BYTES,
    MAX_NEEDS, MAX_PARALLEL, MAX_RETRY, MAX_RULE_PATHS, MAX_RULES, MAX_SCRIPT_BYTES,
    MAX_SCRIPT_LINES, MAX_SCRIPT_NESTING, MAX_START_IN_SECS, MAX_TAGS, MAX_TIMEOUT_SECS,
    MIN_PARALLEL,
};
use crate::status::FailureReason;
use crate::vars::{Variable, validate_key};
use crate::yaml::{self, Location, Map, Node, Value};

/// When a job runs relative to earlier results.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum When {
    /// Run when all earlier jobs (or all `needs`) succeeded.
    OnSuccess,
    /// Run when at least one earlier job failed.
    OnFailure,
    /// Run regardless.
    Always,
    /// Wait for a user to start it.
    Manual,
    /// Run after `start_in`.
    Delayed,
    /// Never run (drops the job; only meaningful in `rules`).
    Never,
}

impl When {
    /// Parses a keyword value.
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "on_success" => When::OnSuccess,
            "on_failure" => When::OnFailure,
            "always" => When::Always,
            "manual" => When::Manual,
            "delayed" => When::Delayed,
            "never" => When::Never,
            _ => return None,
        })
    }

    /// The keyword value.
    pub fn as_str(self) -> &'static str {
        match self {
            When::OnSuccess => "on_success",
            When::OnFailure => "on_failure",
            When::Always => "always",
            When::Manual => "manual",
            When::Delayed => "delayed",
            When::Never => "never",
        }
    }
}

/// When artifacts or caches are uploaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UploadWhen {
    /// Only when the job succeeds.
    #[default]
    OnSuccess,
    /// Only when the job fails.
    OnFailure,
    /// Always.
    Always,
}

impl UploadWhen {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "on_success" => UploadWhen::OnSuccess,
            "on_failure" => UploadWhen::OnFailure,
            "always" => UploadWhen::Always,
            _ => return None,
        })
    }
}

/// Image pull policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PullPolicy {
    /// Always pull.
    Always,
    /// Never pull.
    Never,
    /// Pull only when the image is missing.
    IfNotPresent,
}

/// `image`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    /// Image reference (variables are expanded by the runner).
    pub name: String,
    /// Entrypoint override.
    pub entrypoint: Option<Vec<String>>,
    /// Allowed pull policies, in preference order (empty: the runner's default).
    #[serde(default)]
    pub pull_policy: Vec<PullPolicy>,
}

/// A YAML variable (`variables:` entries).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct YamlVariable {
    /// Name.
    pub key: String,
    /// Value.
    pub value: String,
    /// Description shown on the "Run pipeline" form (global variables only).
    pub description: Option<String>,
    /// `expand: false` → the value is used literally.
    pub expand: bool,
}

impl YamlVariable {
    /// Converts to a [`Variable`] (YAML variables are never masked or protected).
    pub fn to_variable(&self) -> Variable {
        let mut v = Variable::new(self.key.clone(), self.value.clone());
        v.raw = !self.expand;
        v
    }
}

/// `services` entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Service {
    /// Image reference.
    pub name: String,
    /// Hostname alias on the job network.
    pub alias: Option<String>,
    /// Entrypoint override.
    pub entrypoint: Option<Vec<String>>,
    /// Command override.
    pub command: Option<Vec<String>>,
    /// Service-only variables.
    #[serde(default)]
    pub variables: Vec<YamlVariable>,
}

/// One `needs` entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Need {
    /// The needed job's (expanded) name.
    pub job: String,
    /// Download its artifacts.
    pub artifacts: bool,
    /// Ignore the need when the job is not in the pipeline.
    pub optional: bool,
}

/// `artifacts:reports`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ArtifactReports {
    /// JUnit XML report paths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub junit: Vec<String>,
}

/// `artifacts`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifacts {
    /// Archive name (runner-expanded).
    pub name: Option<String>,
    /// Paths to upload.
    #[serde(default)]
    pub paths: Vec<String>,
    /// Paths to leave out.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Expiry as written (`1 week`, `never`, …); validated.
    pub expire_in: Option<String>,
    /// When to upload.
    pub when: UploadWhen,
    /// Include untracked files.
    pub untracked: bool,
    /// Reports.
    pub reports: ArtifactReports,
}

impl Artifacts {
    /// The expiry in seconds: `Ok(None)` for no expiry set, `Ok(Some(None))` for `never`.
    pub fn expire_in_seconds(&self) -> Option<Option<u64>> {
        let raw = self.expire_in.as_deref()?;
        if raw.trim().eq_ignore_ascii_case("never") {
            return Some(None);
        }
        parse_duration(raw).ok().map(Some)
    }
}

/// `cache:key`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheKey {
    /// A literal key (runner-expanded).
    Literal(String),
    /// A key computed by the server from the listed files at the pipeline's commit.
    Files {
        /// 1–2 files.
        files: Vec<String>,
        /// Optional prefix.
        prefix: Option<String>,
    },
}

/// `cache` entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cache {
    /// Key (`default` when not set).
    pub key: CacheKey,
    /// Cached paths.
    #[serde(default)]
    pub paths: Vec<String>,
    /// `pull`, `push`, `pull-push` or a `$VARIABLE` resolving to one of them.
    pub policy: String,
    /// When to save.
    pub when: UploadWhen,
    /// Cache untracked files.
    pub untracked: bool,
}

/// A `retry:when` value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum RetryWhen {
    /// Retry on any failure.
    Always,
    /// Retry on this failure reason.
    Reason(FailureReason),
}

impl RetryWhen {
    /// Parses a keyword value.
    pub fn parse(s: &str) -> Option<Self> {
        if s == "always" {
            return Some(RetryWhen::Always);
        }
        FailureReason::parse(s).map(RetryWhen::Reason)
    }

    /// Whether this value covers `reason`.
    pub fn covers(self, reason: FailureReason) -> bool {
        match self {
            RetryWhen::Always => true,
            RetryWhen::Reason(r) => r == reason,
        }
    }
}

impl TryFrom<String> for RetryWhen {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        RetryWhen::parse(&s).ok_or_else(|| format!("unknown retry:when value `{s}`"))
    }
}

impl From<RetryWhen> for String {
    fn from(w: RetryWhen) -> String {
        match w {
            RetryWhen::Always => "always".into(),
            RetryWhen::Reason(r) => r.as_str().into(),
        }
    }
}

/// `retry`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryPolicy {
    /// Automatic retries after the first attempt (0–2).
    pub max: u8,
    /// Which failures are retried (default: `always`).
    pub when: Vec<RetryWhen>,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        RetryPolicy {
            max: 0,
            when: vec![RetryWhen::Always],
        }
    }
}

/// `parallel`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parallel {
    /// `parallel: N`.
    Count(u32),
    /// `parallel: matrix`: each entry maps variable names to their values.
    Matrix(Vec<Vec<(String, Vec<String>)>>),
}

/// `rules:changes`.
#[derive(Clone, Debug)]
pub struct Changes {
    /// Glob patterns (variables are expanded at evaluation time).
    pub paths: Vec<String>,
    /// Compare against this ref instead of the pipeline's default diff.
    pub compare_to: Option<String>,
}

/// One rule of `rules` or `workflow:rules`.
#[derive(Clone, Debug)]
pub struct Rule {
    /// `if`.
    pub if_expr: Option<Expression>,
    /// `changes`.
    pub changes: Option<Changes>,
    /// `exists` glob patterns.
    pub exists: Option<Vec<String>>,
    /// `when` (job default when absent).
    pub when: Option<When>,
    /// `start_in` in seconds (with `when: delayed`).
    pub start_in: Option<u64>,
    /// `allow_failure`.
    pub allow_failure: Option<bool>,
    /// `variables` applied when the rule matches.
    pub variables: Vec<YamlVariable>,
}

/// `only` / `except`: `refs`, `variables` and `changes`.
///
/// `only` needs every kind that is given to match; `except` excludes the job when any does
/// (GitLab's `Gitlab::Ci::Build::Policy`).
#[derive(Clone, Debug, Default)]
pub struct RefPolicy {
    /// Ref patterns: `branches`, `tags`, `merge_requests`, source names, `/regex/`, literal
    /// ref names, each optionally suffixed with `@project/path`.
    pub refs: Vec<String>,
    /// `variables`: expressions, any of which may match.
    pub variables: Vec<Expression>,
    /// `changes`: glob patterns, any of which may match a changed path.
    pub changes: Vec<String>,
}

/// `inherit:variables`: which global `variables` a job receives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Inherit {
    /// All of them (the default).
    #[default]
    All,
    /// None of them (`false`).
    None,
    /// Only the listed ones.
    Only(Vec<String>),
}

impl Inherit {
    /// Whether `name` is inherited.
    pub fn allows(&self, name: &str) -> bool {
        match self {
            Inherit::All => true,
            Inherit::None => false,
            Inherit::Only(names) => names.iter().any(|n| n == name),
        }
    }
}

/// Which executor runs a job.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Executor {
    /// The runner's normal executor (docker or shell).
    #[default]
    Default,
    /// The BiGit AI agent executor.
    Agent,
}

/// A job after `extends`, `default` and `parallel` expansion.
#[derive(Clone, Debug)]
pub struct Job {
    /// The job name (`build`, `test 1/3`, `deploy: [aws, eu]`).
    pub name: String,
    /// The name as written in YAML before `parallel` expansion.
    pub base_name: String,
    /// `(CI_NODE_INDEX, CI_NODE_TOTAL)` for parallel jobs.
    pub node: Option<(u32, u32)>,
    /// Variables generated by `parallel:matrix`.
    pub matrix_variables: Vec<YamlVariable>,
    /// Stage name.
    pub stage: String,
    /// Index of the stage in [`Config::stages`].
    pub stage_index: usize,
    /// `image`.
    pub image: Option<Image>,
    /// `services`.
    pub services: Vec<Service>,
    /// `before_script` (flattened).
    pub before_script: Vec<String>,
    /// `script` (flattened).
    pub script: Vec<String>,
    /// `after_script` (flattened).
    pub after_script: Vec<String>,
    /// Job `variables`.
    pub variables: Vec<YamlVariable>,
    /// `rules` (`None`: not set).
    pub rules: Option<Vec<Rule>>,
    /// `only`.
    pub only: Option<RefPolicy>,
    /// `except`.
    pub except: Option<RefPolicy>,
    /// `when`.
    pub when: When,
    /// `start_in` seconds.
    pub start_in: Option<u64>,
    /// Whether `allow_failure` was set explicitly.
    pub allow_failure_set: bool,
    /// `allow_failure` (defaults to `true` for `when: manual`).
    pub allow_failure: bool,
    /// `allow_failure:exit_codes`.
    pub allow_failure_exit_codes: Vec<i32>,
    /// `retry`.
    pub retry: RetryPolicy,
    /// `timeout` seconds.
    pub timeout: Option<u64>,
    /// `tags`.
    pub tags: Vec<String>,
    /// `needs` (`None`: stage scheduling; `Some([])`: start immediately).
    pub needs: Option<Vec<Need>>,
    /// `dependencies` (`None`: all artifacts of earlier stages).
    pub dependencies: Option<Vec<String>>,
    /// `artifacts`.
    pub artifacts: Option<Artifacts>,
    /// `cache` (up to 4).
    pub cache: Vec<Cache>,
    /// `interruptible`.
    pub interruptible: bool,
    /// `resource_group`.
    pub resource_group: Option<String>,
    /// `coverage` regex literal.
    pub coverage: Option<String>,
    /// `environment:name`.
    pub environment: Option<String>,
    /// `inherit:variables`.
    pub inherit_variables: Inherit,
    /// `executor`.
    pub executor: Executor,
    /// Where the job is defined.
    pub location: Option<crate::diag::SourceLocation>,
}

/// `workflow`.
#[derive(Clone, Debug, Default)]
pub struct Workflow {
    /// `workflow:name` (variables expanded at plan time).
    pub name: Option<String>,
    /// `workflow:rules`.
    pub rules: Option<Vec<Rule>>,
}

/// Options for loading a configuration.
#[derive(Clone, Debug)]
pub struct ParseOptions {
    /// Name of the main file, used in diagnostics.
    pub config_file: String,
    /// Allow `executor: agent` in user YAML (`ai.allow_yaml_agent_jobs`).
    pub allow_agent_executor: bool,
}

impl Default for ParseOptions {
    fn default() -> Self {
        ParseOptions {
            config_file: ".bigit-ci.yml".into(),
            allow_agent_executor: false,
        }
    }
}

/// A validated configuration.
#[derive(Clone, Debug)]
pub struct Config {
    /// Stages in order, always starting with `.pre` and ending with `.post`.
    pub stages: Vec<String>,
    /// Global `variables`.
    pub variables: Vec<YamlVariable>,
    /// `workflow`.
    pub workflow: Option<Workflow>,
    /// Visible jobs after expansion, in definition order.
    pub jobs: Vec<Job>,
    /// Warnings found while loading.
    pub warnings: Vec<Diagnostic>,
    /// Included files.
    pub includes: Vec<IncludeSummary>,
    /// The merged document (after `include` and `extends`).
    pub merged: Node,
}

/// A configuration that failed validation.
#[derive(Clone, Debug)]
pub struct ConfigErrors {
    /// Errors.
    pub errors: Vec<Diagnostic>,
    /// Warnings.
    pub warnings: Vec<Diagnostic>,
    /// Included files that were resolved before the failure.
    pub includes: Vec<IncludeSummary>,
    /// The merged document, when the YAML could be loaded and merged.
    pub merged: Option<Node>,
}

impl std::fmt::Display for ConfigErrors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let msgs: Vec<String> = self.errors.iter().map(ToString::to_string).collect();
        f.write_str(&msgs.join("; "))
    }
}

impl std::error::Error for ConfigErrors {}

impl Config {
    /// Loads, merges and validates a configuration.
    pub fn load(
        source: &str,
        resolver: &dyn IncludeResolver,
        opts: &ParseOptions,
    ) -> Result<Config, ConfigErrors> {
        let mut d = Diags::new(&opts.config_file);
        let mut st = IncludeState::new(resolver, source.len());
        let fail = |d: Diags, st: IncludeState<'_>, merged: Option<Node>| {
            let (errors, warnings) = d.finish();
            ConfigErrors {
                errors,
                warnings,
                includes: st.summaries,
                merged,
            }
        };
        if source.len() > MAX_CONFIG_BYTES {
            d.error(
                &Path::root(),
                None,
                format!("the configuration is too large (maximum is {MAX_CONFIG_BYTES} bytes)"),
            );
            return Err(fail(d, st, None));
        }
        let loaded = match yaml::load(source, 0) {
            Ok(l) => l,
            Err(e) => {
                d.error(&Path::root(), e.loc, e.message);
                return Err(fail(d, st, None));
            }
        };
        for k in &loaded.duplicate_keys {
            d.warning(
                &Path::root(),
                Some(k.loc),
                format!(
                    "key `{}` is defined more than once; the last value is used",
                    k.name
                ),
            );
        }
        let Some(root) = loaded.root else {
            d.error(
                &Path::root(),
                None,
                format!("Please provide content of {}", opts.config_file),
            );
            return Err(fail(d, st, None));
        };
        if root.as_map().is_none() {
            d.error(
                &Path::root(),
                Some(root.loc),
                "Invalid configuration format: the root must be a hash",
            );
            return Err(fail(d, st, None));
        }
        let mut merged = include::expand_includes(root, None, None, &mut st, &mut d);
        if let Value::Map(m) = &mut merged.value {
            include::resolve_extends(m, &mut d);
        }
        let parsed = {
            let Value::Map(m) = &merged.value else {
                unreachable_map(&mut d);
                return Err(fail(d, st, Some(merged)));
            };
            parse_root(m, opts, &mut d)
        };
        if d.has_errors() {
            return Err(fail(d, st, Some(merged)));
        }
        let (stages, variables, workflow, jobs) = parsed;
        let (_, warnings) = d.finish();
        Ok(Config {
            stages,
            variables,
            workflow,
            jobs,
            warnings,
            includes: st.summaries,
            merged,
        })
    }

    /// Whether any rule asks for merge request pipelines
    /// (`$CI_PIPELINE_SOURCE == "merge_request_event"` or `only: [merge_requests]`).
    /// CI_SPEC §4: such projects get a merge request pipeline instead of a branch pipeline.
    pub fn wants_merge_request_pipelines(&self) -> bool {
        let rule_mentions = |rules: &Option<Vec<Rule>>| {
            rules.iter().flatten().any(|r| {
                r.if_expr.as_ref().is_some_and(|e| {
                    e.compares_variable_to("CI_PIPELINE_SOURCE", "merge_request_event")
                })
            })
        };
        self.workflow
            .as_ref()
            .is_some_and(|w| rule_mentions(&w.rules))
            || self.jobs.iter().any(|j| {
                rule_mentions(&j.rules)
                    || j.only
                        .as_ref()
                        .is_some_and(|o| o.refs.iter().any(|r| r == "merge_requests"))
            })
    }

    /// Looks a job up by (expanded) name.
    pub fn job(&self, name: &str) -> Option<&Job> {
        self.jobs.iter().find(|j| j.name == name)
    }
}

fn unreachable_map(d: &mut Diags) {
    d.error(
        &Path::root(),
        None,
        "Invalid configuration format: the root must be a hash",
    );
}

// ---------------------------------------------------------------------------------------
// Keyword sets

const ROOT_KEYWORDS: &[&str] = &["stages", "variables", "default", "workflow"];

const JOB_KEYS: &[&str] = &[
    "script",
    "before_script",
    "after_script",
    "image",
    "services",
    "stage",
    "needs",
    "dependencies",
    "rules",
    "only",
    "except",
    "when",
    "start_in",
    "allow_failure",
    "retry",
    "timeout",
    "tags",
    "variables",
    "artifacts",
    "cache",
    "parallel",
    "extends",
    "interruptible",
    "resource_group",
    "coverage",
    "environment",
    "inherit",
    "executor",
];

const DEFAULT_KEYS: &[&str] = &[
    "image",
    "services",
    "before_script",
    "after_script",
    "cache",
    "artifacts",
    "tags",
    "retry",
    "timeout",
    "interruptible",
];

/// GitLab keywords BiGit knows about but does not support (CI_SPEC §2).
const UNSUPPORTED: &[(&str, &str)] = &[
    ("trigger", ""),
    ("release", " (planned)"),
    ("pages", ""),
    ("secrets", ""),
    ("hooks", ""),
    ("id_tokens", ""),
    ("identity", ""),
    ("dast_configuration", ""),
    ("run", ""),
    ("inputs", ""),
    ("manual_confirmation", ""),
    ("publish", ""),
    ("description", ""),
];

/// GitLab's deprecated globals: at the top level they set the same key of `default`.
const DEPRECATED_GLOBALS: &[&str] = &[
    "image",
    "services",
    "cache",
    "before_script",
    "after_script",
];

fn check_keys(map: &Map, allowed: &[&str], p: &Path, d: &mut Diags) {
    for (k, _) in map.iter() {
        if allowed.contains(&k.name.as_str()) {
            continue;
        }
        if let Some((_, note)) = UNSUPPORTED.iter().find(|(n, _)| *n == k.name) {
            d.error(
                &p.child(&k.name),
                Some(k.loc),
                format!("uses `{}:`, which is not supported in BiGit{note}", k.name),
            );
        } else {
            d.error(
                p,
                Some(k.loc),
                format!("config contains unknown key `{}`", k.name),
            );
        }
    }
}

/// Returns the value of `key` unless it is absent or `null`.
fn get<'a>(m: &'a Map, key: &str) -> Option<&'a Node> {
    m.get(key).filter(|n| n.value != Value::Null)
}

fn string(n: &Node, p: &Path, d: &mut Diags) -> Option<String> {
    match &n.value {
        Value::Str(s) => Some(s.clone()),
        _ => {
            d.error(
                p,
                Some(n.loc),
                format!("config should be a string, not {}", n.type_name()),
            );
            None
        }
    }
}

fn name_string(n: &Node, p: &Path, d: &mut Diags) -> Option<String> {
    let s = string(n, p, d)?;
    if s.trim().is_empty() {
        d.error(p, Some(n.loc), "config can't be blank");
        return None;
    }
    if s.len() > MAX_NAME_BYTES {
        d.error(
            p,
            Some(n.loc),
            format!("config is too long (maximum is {MAX_NAME_BYTES} characters)"),
        );
        return None;
    }
    Some(s)
}

fn boolean(n: &Node, p: &Path, d: &mut Diags) -> Option<bool> {
    match n.value {
        Value::Bool(b) => Some(b),
        _ => {
            d.error(
                p,
                Some(n.loc),
                "config should be a boolean value (true or false)",
            );
            None
        }
    }
}

fn string_list(n: &Node, p: &Path, d: &mut Diags) -> Option<Vec<String>> {
    let Some(items) = n.as_seq() else {
        d.error(p, Some(n.loc), "config should be an array of strings");
        return None;
    };
    let mut out = Vec::with_capacity(items.len());
    let mut ok = true;
    for (i, it) in items.iter().enumerate() {
        match it.as_str() {
            Some(s) => out.push(s.to_owned()),
            None => {
                d.error(&p.index(i), Some(it.loc), "config should be a string");
                ok = false;
            }
        }
    }
    ok.then_some(out)
}

fn string_or_list(n: &Node, p: &Path, d: &mut Diags) -> Option<Vec<String>> {
    match &n.value {
        Value::Str(s) => Some(vec![s.clone()]),
        Value::Seq(_) => string_list(n, p, d),
        _ => {
            d.error(
                p,
                Some(n.loc),
                "config should be a string or an array of strings",
            );
            None
        }
    }
}

fn map_of<'a>(n: &'a Node, p: &Path, d: &mut Diags) -> Option<&'a Map> {
    let m = n.as_map();
    if m.is_none() {
        d.error(
            p,
            Some(n.loc),
            format!("config should be a hash, not {}", n.type_name()),
        );
    }
    m
}

fn duration(n: &Node, p: &Path, d: &mut Diags, max: u64) -> Option<u64> {
    let Some(text) = n
        .scalar_text()
        .filter(|_| !matches!(n.value, Value::Bool(_)))
    else {
        d.error(p, Some(n.loc), "config should be a duration");
        return None;
    };
    match parse_duration(&text) {
        Ok(0) => {
            d.error(
                p,
                Some(n.loc),
                "config should be a duration greater than zero",
            );
            None
        }
        Ok(s) if s > max => {
            d.error(
                p,
                Some(n.loc),
                format!("config should not exceed {} days", max / 86_400),
            );
            None
        }
        Ok(s) => Some(s),
        Err(e) => {
            d.error(p, Some(n.loc), format!("config should be a duration: {e}"));
            None
        }
    }
}

// ---------------------------------------------------------------------------------------
// Scripts and variables

fn script(n: &Node, p: &Path, d: &mut Diags) -> Option<Vec<String>> {
    fn walk(
        n: &Node,
        depth: usize,
        out: &mut Vec<String>,
        bytes: &mut usize,
    ) -> Result<(), &'static str> {
        match &n.value {
            Value::Str(s) => {
                *bytes += s.len();
                out.push(s.clone());
                Ok(())
            }
            Value::Seq(items) if depth < MAX_SCRIPT_NESTING => {
                for it in items {
                    walk(it, depth + 1, out, bytes)?;
                }
                Ok(())
            }
            _ => Err("config should be a string or a nested array of strings up to 10 levels deep"),
        }
    }
    let mut out = Vec::new();
    let mut bytes = 0;
    if let Err(e) = walk(n, 0, &mut out, &mut bytes) {
        d.error(p, Some(n.loc), e);
        return None;
    }
    if out.len() > MAX_SCRIPT_LINES {
        d.error(
            p,
            Some(n.loc),
            format!("config has too many lines (maximum is {MAX_SCRIPT_LINES})"),
        );
        return None;
    }
    if bytes > MAX_SCRIPT_BYTES {
        d.error(
            p,
            Some(n.loc),
            format!("config is too large (maximum is {MAX_SCRIPT_BYTES} bytes)"),
        );
        return None;
    }
    Some(out)
}

fn variables(
    n: &Node,
    p: &Path,
    d: &mut Diags,
    allow_description: bool,
) -> Option<Vec<YamlVariable>> {
    let m = map_of(n, p, d)?;
    let mut out = Vec::with_capacity(m.len());
    let mut ok = true;
    for (k, v) in m.iter() {
        let vp = p.child(&k.name);
        if let Err(e) = validate_key(&k.name) {
            d.error(&vp, Some(k.loc), e.to_string());
            ok = false;
            continue;
        }
        let parsed = match &v.value {
            Value::Map(vm) => {
                check_keys(vm, &["value", "description", "expand", "options"], &vp, d);
                if !allow_description && vm.contains("description") {
                    d.error(
                        &vp.child("description"),
                        None,
                        "is only allowed in global `variables`",
                    );
                }
                if vm.contains("options") {
                    d.error(
                        &vp.child("options"),
                        None,
                        "uses `options:`, which is not supported in BiGit",
                    );
                }
                let value = match get(vm, "value") {
                    None => Some(String::new()),
                    Some(x) => x.scalar_text().or_else(|| {
                        d.error(&vp.child("value"), Some(x.loc), "config should be a string");
                        None
                    }),
                };
                let description =
                    get(vm, "description").and_then(|x| string(x, &vp.child("description"), d));
                let expand = get(vm, "expand")
                    .and_then(|x| boolean(x, &vp.child("expand"), d))
                    .unwrap_or(true);
                value.map(|value| YamlVariable {
                    key: k.name.clone(),
                    value,
                    description,
                    expand,
                })
            }
            Value::Null | Value::Seq(_) => {
                d.error(
                    &vp,
                    Some(v.loc),
                    "config should be a string or a hash with `value`",
                );
                None
            }
            _ => v.scalar_text().map(|value| YamlVariable {
                key: k.name.clone(),
                value,
                description: None,
                expand: true,
            }),
        };
        match parsed {
            Some(x) => out.push(x),
            None => ok = false,
        }
    }
    ok.then_some(out)
}

// ---------------------------------------------------------------------------------------
// Keyword parsers

fn image(n: &Node, p: &Path, d: &mut Diags) -> Option<Image> {
    match &n.value {
        Value::Str(s) if !s.trim().is_empty() => Some(Image {
            name: s.clone(),
            entrypoint: None,
            pull_policy: Vec::new(),
        }),
        Value::Map(m) => {
            check_keys(m, &["name", "entrypoint", "pull_policy"], p, d);
            for unsupported in ["docker", "kubernetes"] {
                if m.contains(unsupported) {
                    d.error(
                        &p.child(unsupported),
                        None,
                        format!("uses `{unsupported}:`, which is not supported in BiGit"),
                    );
                }
            }
            let name = match get(m, "name") {
                Some(x) => name_string(x, &p.child("name"), d)?,
                None => {
                    d.error(p, Some(n.loc), "config requires `name`");
                    return None;
                }
            };
            let entrypoint =
                get(m, "entrypoint").and_then(|x| string_list(x, &p.child("entrypoint"), d));
            let pull_policy = match get(m, "pull_policy") {
                None => Vec::new(),
                Some(x) => {
                    let list = string_or_list(x, &p.child("pull_policy"), d)?;
                    let mut out = Vec::new();
                    for s in list {
                        match s.as_str() {
                            "always" => out.push(PullPolicy::Always),
                            "never" => out.push(PullPolicy::Never),
                            "if-not-present" => out.push(PullPolicy::IfNotPresent),
                            other => {
                                d.error(
                                    &p.child("pull_policy"),
                                    Some(x.loc),
                                    format!("contains unknown policy `{other}` (use always, never or if-not-present)"),
                                );
                                return None;
                            }
                        }
                    }
                    out
                }
            };
            Some(Image {
                name,
                entrypoint,
                pull_policy,
            })
        }
        _ => {
            d.error(p, Some(n.loc), "config should be a string or a hash");
            None
        }
    }
}

fn services(n: &Node, p: &Path, d: &mut Diags) -> Option<Vec<Service>> {
    let Some(items) = n.as_seq() else {
        d.error(
            p,
            Some(n.loc),
            "config should be an array of strings or hashes",
        );
        return None;
    };
    let mut out = Vec::new();
    for (i, it) in items.iter().enumerate() {
        let sp = p.index(i);
        match &it.value {
            Value::Str(s) if !s.trim().is_empty() => out.push(Service {
                name: s.clone(),
                alias: None,
                entrypoint: None,
                command: None,
                variables: Vec::new(),
            }),
            Value::Map(m) => {
                check_keys(
                    m,
                    &["name", "alias", "entrypoint", "command", "variables"],
                    &sp,
                    d,
                );
                let Some(name) = get(m, "name").and_then(|x| name_string(x, &sp.child("name"), d))
                else {
                    if get(m, "name").is_none() {
                        d.error(&sp, Some(it.loc), "config requires `name`");
                    }
                    continue;
                };
                let alias = get(m, "alias").and_then(|x| name_string(x, &sp.child("alias"), d));
                if let Some(a) = &alias
                    && !a
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
                {
                    d.error(
                        &sp.child("alias"),
                        None,
                        "config can contain only letters, digits, '-', '_' and '.'",
                    );
                }
                out.push(Service {
                    name,
                    alias,
                    entrypoint: get(m, "entrypoint")
                        .and_then(|x| string_list(x, &sp.child("entrypoint"), d)),
                    command: get(m, "command")
                        .and_then(|x| string_list(x, &sp.child("command"), d)),
                    variables: get(m, "variables")
                        .and_then(|x| variables(x, &sp.child("variables"), d, false))
                        .unwrap_or_default(),
                });
            }
            _ => d.error(&sp, Some(it.loc), "config should be a string or a hash"),
        }
    }
    Some(out)
}

fn needs(n: &Node, p: &Path, d: &mut Diags) -> Option<Vec<Need>> {
    let Some(items) = n.as_seq() else {
        d.error(
            p,
            Some(n.loc),
            "config should be an array of strings or hashes",
        );
        return None;
    };
    let mut out: Vec<Need> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        let np = p.index(i);
        let need = match &it.value {
            Value::Str(s) => Need {
                job: s.clone(),
                artifacts: true,
                optional: false,
            },
            Value::Map(m) => {
                for k in ["project", "pipeline", "ref", "parallel"] {
                    if m.contains(k) {
                        d.error(
                            &np.child(k),
                            None,
                            format!("uses `needs:{k}`, which is not supported in BiGit"),
                        );
                    }
                }
                check_keys(
                    m,
                    &[
                        "job",
                        "artifacts",
                        "optional",
                        "project",
                        "pipeline",
                        "ref",
                        "parallel",
                    ],
                    &np,
                    d,
                );
                let Some(job) = get(m, "job").and_then(|x| name_string(x, &np.child("job"), d))
                else {
                    if get(m, "job").is_none() {
                        d.error(&np, Some(it.loc), "config requires `job`");
                    }
                    continue;
                };
                Need {
                    job,
                    artifacts: get(m, "artifacts")
                        .and_then(|x| boolean(x, &np.child("artifacts"), d))
                        .unwrap_or(true),
                    optional: get(m, "optional")
                        .and_then(|x| boolean(x, &np.child("optional"), d))
                        .unwrap_or(false),
                }
            }
            _ => {
                d.error(&np, Some(it.loc), "config should be a string or a hash");
                continue;
            }
        };
        if !out.iter().any(|x| x.job == need.job) {
            out.push(need);
        }
    }
    Some(out)
}

fn artifacts(n: &Node, p: &Path, d: &mut Diags) -> Option<Artifacts> {
    let m = map_of(n, p, d)?;
    check_keys(
        m,
        &[
            "paths",
            "exclude",
            "name",
            "expire_in",
            "when",
            "untracked",
            "reports",
            "expose_as",
            "public",
            "access",
        ],
        p,
        d,
    );
    for k in ["expose_as", "public", "access"] {
        if m.contains(k) {
            d.error(
                &p.child(k),
                None,
                format!("uses `artifacts:{k}`, which is not supported in BiGit"),
            );
        }
    }
    let mut a = Artifacts {
        name: get(m, "name").and_then(|x| string(x, &p.child("name"), d)),
        paths: get(m, "paths")
            .and_then(|x| string_list(x, &p.child("paths"), d))
            .unwrap_or_default(),
        exclude: get(m, "exclude")
            .and_then(|x| string_list(x, &p.child("exclude"), d))
            .unwrap_or_default(),
        expire_in: None,
        when: UploadWhen::OnSuccess,
        untracked: get(m, "untracked")
            .and_then(|x| boolean(x, &p.child("untracked"), d))
            .unwrap_or(false),
        reports: ArtifactReports::default(),
    };
    if let Some(x) = get(m, "expire_in") {
        match x.scalar_text() {
            Some(t) if t.trim().eq_ignore_ascii_case("never") => a.expire_in = Some(t),
            Some(t) => match parse_duration(&t) {
                Ok(_) => a.expire_in = Some(t),
                Err(e) => d.error(
                    &p.child("expire_in"),
                    Some(x.loc),
                    format!("config should be a duration: {e}"),
                ),
            },
            None => d.error(
                &p.child("expire_in"),
                Some(x.loc),
                "config should be a duration",
            ),
        }
    }
    if let Some(x) = get(m, "when") {
        match x.as_str().and_then(UploadWhen::parse) {
            Some(w) => a.when = w,
            None => d.error(
                &p.child("when"),
                Some(x.loc),
                "config should be one of: on_success, on_failure, always",
            ),
        }
    }
    if let Some(x) = get(m, "reports") {
        let rp = p.child("reports");
        if let Some(rm) = map_of(x, &rp, d) {
            for (k, v) in rm.iter() {
                if k.name == "junit" {
                    if let Some(list) = string_or_list(v, &rp.child("junit"), d) {
                        a.reports.junit = list;
                    }
                } else {
                    d.warning(
                        &rp.child(&k.name),
                        Some(k.loc),
                        format!(
                            "`artifacts:reports:{}` is not supported in BiGit and is ignored",
                            k.name
                        ),
                    );
                }
            }
        }
    }
    Some(a)
}

fn cache_entry(n: &Node, p: &Path, d: &mut Diags) -> Option<Cache> {
    let m = map_of(n, p, d)?;
    check_keys(
        m,
        &[
            "key",
            "paths",
            "policy",
            "when",
            "untracked",
            "unprotect",
            "fallback_keys",
        ],
        p,
        d,
    );
    for k in ["unprotect", "fallback_keys"] {
        if m.contains(k) {
            d.error(
                &p.child(k),
                None,
                format!("uses `cache:{k}`, which is not supported in BiGit"),
            );
        }
    }
    let key = match get(m, "key") {
        None => CacheKey::Literal("default".into()),
        Some(k) => match &k.value {
            Value::Map(km) => {
                let kp = p.child("key");
                check_keys(km, &["files", "prefix"], &kp, d);
                let files = match get(km, "files") {
                    Some(f) => string_list(f, &kp.child("files"), d)?,
                    None => {
                        d.error(&kp, Some(k.loc), "config requires `files`");
                        return None;
                    }
                };
                if files.is_empty() || files.len() > MAX_CACHE_KEY_FILES {
                    d.error(
                        &kp.child("files"),
                        Some(k.loc),
                        format!("config should list 1 to {MAX_CACHE_KEY_FILES} files"),
                    );
                    return None;
                }
                for f in &files {
                    if let Err(e) = include::validate_repo_path(f) {
                        d.error(&kp.child("files"), Some(k.loc), e);
                        return None;
                    }
                }
                let prefix = get(km, "prefix").and_then(|x| x.scalar_text());
                CacheKey::Files { files, prefix }
            }
            Value::Seq(_) | Value::Null => {
                d.error(
                    &p.child("key"),
                    Some(k.loc),
                    "config should be a string or a hash with `files`",
                );
                return None;
            }
            _ => {
                let s = k.scalar_text().unwrap_or_default();
                if s.contains('/')
                    || s.to_ascii_lowercase().contains("%2f")
                    || s == "."
                    || s == ".."
                    || s.is_empty()
                {
                    d.error(&p.child("key"), Some(k.loc), "config cannot contain the \"/\" character, be \".\" or \"..\", or be empty");
                    return None;
                }
                CacheKey::Literal(s)
            }
        },
    };
    let policy = match get(m, "policy") {
        None => "pull-push".to_owned(),
        Some(x) => {
            let s = x.as_str().unwrap_or_default();
            let var = s
                .strip_prefix('$')
                .is_some_and(|v| validate_key(v.trim_matches(['{', '}'])).is_ok());
            if matches!(s, "pull" | "push" | "pull-push") || var {
                s.to_owned()
            } else {
                d.error(
                    &p.child("policy"),
                    Some(x.loc),
                    "config should be a variable or one of: pull-push, push, pull",
                );
                return None;
            }
        }
    };
    let when = match get(m, "when") {
        None => UploadWhen::OnSuccess,
        Some(x) => match x.as_str().and_then(UploadWhen::parse) {
            Some(w) => w,
            None => {
                d.error(
                    &p.child("when"),
                    Some(x.loc),
                    "config should be one of: on_success, on_failure, always",
                );
                return None;
            }
        },
    };
    Some(Cache {
        key,
        paths: get(m, "paths")
            .and_then(|x| string_list(x, &p.child("paths"), d))
            .unwrap_or_default(),
        policy,
        when,
        untracked: get(m, "untracked")
            .and_then(|x| boolean(x, &p.child("untracked"), d))
            .unwrap_or(false),
    })
}

fn cache(n: &Node, p: &Path, d: &mut Diags) -> Option<Vec<Cache>> {
    match &n.value {
        Value::Seq(items) => {
            if items.len() > MAX_CACHES {
                d.error(
                    p,
                    Some(n.loc),
                    format!("config can have at most {MAX_CACHES} caches"),
                );
                return None;
            }
            let mut out = Vec::new();
            for (i, it) in items.iter().enumerate() {
                out.push(cache_entry(it, &p.index(i), d)?);
            }
            Some(out)
        }
        _ => cache_entry(n, p, d).map(|c| vec![c]),
    }
}

fn retry(n: &Node, p: &Path, d: &mut Diags) -> Option<RetryPolicy> {
    let max_of = |n: &Node, p: &Path, d: &mut Diags| match n.value {
        Value::Int(i) if (0..=i64::from(MAX_RETRY)).contains(&i) => u8::try_from(i).ok(),
        _ => {
            d.error(
                p,
                Some(n.loc),
                format!("config should be an integer from 0 to {MAX_RETRY}"),
            );
            None
        }
    };
    match &n.value {
        Value::Int(_) => Some(RetryPolicy {
            max: max_of(n, p, d)?,
            when: vec![RetryWhen::Always],
        }),
        Value::Map(m) => {
            check_keys(m, &["max", "when", "exit_codes"], p, d);
            if m.contains("exit_codes") {
                d.error(
                    &p.child("exit_codes"),
                    None,
                    "uses `retry:exit_codes`, which is not supported in BiGit",
                );
            }
            let max = match get(m, "max") {
                Some(x) => max_of(x, &p.child("max"), d)?,
                None => 0,
            };
            let when = match get(m, "when") {
                None => vec![RetryWhen::Always],
                Some(x) => {
                    let list = string_or_list(x, &p.child("when"), d)?;
                    let mut out = Vec::new();
                    for s in list {
                        match RetryWhen::parse(&s) {
                            Some(w) => out.push(w),
                            None => {
                                d.error(
                                    &p.child("when"),
                                    Some(x.loc),
                                    format!("contains unknown value `{s}`"),
                                );
                                return None;
                            }
                        }
                    }
                    out
                }
            };
            Some(RetryPolicy { max, when })
        }
        _ => {
            d.error(
                p,
                Some(n.loc),
                "config should be either an integer or a hash",
            );
            None
        }
    }
}

fn changes(n: &Node, p: &Path, d: &mut Diags) -> Option<Changes> {
    let (paths, compare_to) = match &n.value {
        Value::Map(m) => {
            check_keys(m, &["paths", "compare_to"], p, d);
            let paths = match get(m, "paths") {
                Some(x) => string_list(x, &p.child("paths"), d)?,
                None => {
                    d.error(p, Some(n.loc), "config requires `paths`");
                    return None;
                }
            };
            let compare_to =
                get(m, "compare_to").and_then(|x| string(x, &p.child("compare_to"), d));
            (paths, compare_to)
        }
        _ => (string_list(n, p, d)?, None),
    };
    if paths.len() > MAX_RULE_PATHS {
        d.error(
            p,
            Some(n.loc),
            format!("config has too many entries (maximum {MAX_RULE_PATHS})"),
        );
        return None;
    }
    check_globs(&paths, n, p, d)?;
    Some(Changes { paths, compare_to })
}

fn exists(n: &Node, p: &Path, d: &mut Diags) -> Option<Vec<String>> {
    let paths = match &n.value {
        Value::Map(m) => {
            check_keys(m, &["paths", "project", "ref"], p, d);
            for k in ["project", "ref"] {
                if m.contains(k) {
                    d.error(
                        &p.child(k),
                        None,
                        format!("uses `exists:{k}`, which is not supported in BiGit"),
                    );
                }
            }
            match get(m, "paths") {
                Some(x) => string_list(x, &p.child("paths"), d)?,
                None => {
                    d.error(p, Some(n.loc), "config requires `paths`");
                    return None;
                }
            }
        }
        _ => string_list(n, p, d)?,
    };
    if paths.len() > MAX_RULE_PATHS {
        d.error(
            p,
            Some(n.loc),
            format!("config has too many entries (maximum {MAX_RULE_PATHS})"),
        );
        return None;
    }
    check_globs(&paths, n, p, d)?;
    Some(paths)
}

fn check_globs(paths: &[String], n: &Node, p: &Path, d: &mut Diags) -> Option<()> {
    for g in paths {
        // Patterns with variables are checked after expansion.
        if g.contains('$') {
            continue;
        }
        if let Err(e) = Glob::new(g) {
            d.error(p, Some(n.loc), format!("`{g}`: {e}"));
            return None;
        }
    }
    Some(())
}

#[derive(Clone, Copy)]
enum RuleKind {
    Job,
    Workflow,
}

fn rules(n: &Node, p: &Path, d: &mut Diags, kind: RuleKind) -> Option<Vec<Rule>> {
    fn flatten<'a>(n: &'a Node, depth: usize, out: &mut Vec<&'a Node>) -> bool {
        match &n.value {
            Value::Seq(items) if depth < MAX_SCRIPT_NESTING => {
                items.iter().all(|i| flatten(i, depth + 1, out))
            }
            Value::Map(_) if depth > 0 => {
                out.push(n);
                true
            }
            _ => false,
        }
    }
    let mut items = Vec::new();
    if !flatten(n, 0, &mut items) {
        d.error(p, Some(n.loc), "config should be an array of hashes");
        return None;
    }
    if items.len() > MAX_RULES {
        d.error(
            p,
            Some(n.loc),
            format!("config has too many rules (maximum is {MAX_RULES})"),
        );
        return None;
    }
    let (allowed, whens): (&[&str], &[When]) = match kind {
        RuleKind::Job => (
            &[
                "if",
                "changes",
                "exists",
                "when",
                "start_in",
                "allow_failure",
                "variables",
            ],
            &[
                When::OnSuccess,
                When::OnFailure,
                When::Always,
                When::Manual,
                When::Delayed,
                When::Never,
            ],
        ),
        RuleKind::Workflow => (
            &["if", "changes", "exists", "when", "variables"],
            &[When::Always, When::Never],
        ),
    };
    let mut out = Vec::new();
    let mut ok = true;
    for (i, it) in items.into_iter().enumerate() {
        let rp = p.index(i);
        let Some(m) = it.as_map() else { continue };
        for (k, _) in m.iter() {
            if !allowed.contains(&k.name.as_str()) {
                let known = [
                    "needs",
                    "interruptible",
                    "auto_cancel",
                    "start_in",
                    "allow_failure",
                ]
                .contains(&k.name.as_str());
                let msg = if known {
                    format!(
                        "uses `rules:{}`, which is not supported here in BiGit",
                        k.name
                    )
                } else {
                    format!("config contains unknown key `{}`", k.name)
                };
                d.error(&rp, Some(k.loc), msg);
                ok = false;
            }
        }
        if m.is_empty() {
            d.error(&rp, Some(it.loc), "config can't be blank");
            ok = false;
            continue;
        }
        let if_expr = match get(m, "if") {
            None => None,
            Some(x) => match x.as_str() {
                Some(s) => match Expression::parse(s) {
                    Ok(e) => Some(e),
                    Err(e) => {
                        d.error(
                            &rp.child("if"),
                            Some(x.loc),
                            format!("invalid expression syntax: {e}"),
                        );
                        ok = false;
                        None
                    }
                },
                None => {
                    d.error(&rp.child("if"), Some(x.loc), "config should be a string");
                    ok = false;
                    None
                }
            },
        };
        let when = match get(m, "when") {
            None => None,
            Some(x) => match x
                .as_str()
                .and_then(When::parse)
                .filter(|w| whens.contains(w))
            {
                Some(w) => Some(w),
                None => {
                    let list: Vec<&str> = whens.iter().map(|w| w.as_str()).collect();
                    d.error(
                        &rp.child("when"),
                        Some(x.loc),
                        format!("config should be one of: {}", list.join(", ")),
                    );
                    ok = false;
                    None
                }
            },
        };
        let start_in = match get(m, "start_in") {
            Some(x) => {
                if when != Some(When::Delayed) {
                    d.error(
                        &rp.child("start_in"),
                        Some(x.loc),
                        "config can only be used with `when: delayed`",
                    );
                    ok = false;
                }
                duration(x, &rp.child("start_in"), d, MAX_START_IN_SECS)
            }
            None => None,
        };
        if when == Some(When::Delayed) && start_in.is_none() && get(m, "start_in").is_none() {
            d.error(
                &rp,
                Some(it.loc),
                "config requires `start_in` with `when: delayed`",
            );
            ok = false;
        }
        let rule = Rule {
            if_expr,
            changes: get(m, "changes").and_then(|x| changes(x, &rp.child("changes"), d)),
            exists: get(m, "exists").and_then(|x| exists(x, &rp.child("exists"), d)),
            when,
            start_in,
            allow_failure: get(m, "allow_failure")
                .and_then(|x| boolean(x, &rp.child("allow_failure"), d)),
            variables: get(m, "variables")
                .and_then(|x| variables(x, &rp.child("variables"), d, false))
                .unwrap_or_default(),
        };
        out.push(rule);
    }
    ok.then_some(out)
}

fn ref_policy(n: &Node, p: &Path, d: &mut Diags) -> Option<RefPolicy> {
    let mut variables = Vec::new();
    let mut changes = Vec::new();
    let refs = match &n.value {
        Value::Map(m) => {
            for (k, _) in m.iter() {
                if !["refs", "variables", "changes"].contains(&k.name.as_str()) {
                    let msg = if k.name == "kubernetes" {
                        "uses `kubernetes:`, which is not supported in BiGit".to_owned()
                    } else {
                        format!("config contains unknown key `{}`", k.name)
                    };
                    d.error(&p.child(&k.name), Some(k.loc), msg);
                }
            }
            if let Some(x) = get(m, "variables") {
                let vp = p.child("variables");
                for source in string_or_list(x, &vp, d)? {
                    match Expression::parse(&source) {
                        Ok(e) => variables.push(e),
                        Err(e) => {
                            d.error(&vp, Some(x.loc), format!("invalid expression syntax: {e}"));
                            return None;
                        }
                    }
                }
            }
            if let Some(x) = get(m, "changes") {
                let cp = p.child("changes");
                changes = string_or_list(x, &cp, d)?;
                check_globs(&changes, x, &cp, d)?;
            }
            match get(m, "refs") {
                Some(x) => string_or_list(x, &p.child("refs"), d)?,
                None => Vec::new(),
            }
        }
        _ => string_or_list(n, p, d)?,
    };
    for r in &refs {
        let pattern = r.split_once('@').map_or(r.as_str(), |(a, _)| a);
        if Pattern::is_literal(pattern)
            && let Err(e) = Pattern::parse_literal(pattern)
        {
            d.error(p, Some(n.loc), e.to_string());
            return None;
        }
    }
    Some(RefPolicy {
        refs,
        variables,
        changes,
    })
}

/// One side of `inherit`: `true`, `false` or a list of names (`allowed`: the valid names).
fn inherit_side(n: &Node, p: &Path, d: &mut Diags, allowed: Option<&[&str]>) -> Option<Inherit> {
    match &n.value {
        Value::Bool(true) => Some(Inherit::All),
        Value::Bool(false) => Some(Inherit::None),
        Value::Seq(_) => {
            let names = string_list(n, p, d)?;
            if let Some(allowed) = allowed
                && let Some(bad) = names.iter().find(|x| !allowed.contains(&x.as_str()))
            {
                d.error(
                    p,
                    Some(n.loc),
                    format!(
                        "config contains unknown key `{bad}`; it can list {}",
                        allowed.join(", ")
                    ),
                );
                return None;
            }
            Some(Inherit::Only(names))
        }
        _ => {
            d.error(
                p,
                Some(n.loc),
                "config should be a boolean or an array of strings",
            );
            None
        }
    }
}

/// `inherit: {default, variables}`: which `default` keys and global variables a job takes.
fn inherit(n: &Node, p: &Path, d: &mut Diags) -> Option<(Inherit, Inherit)> {
    let m = map_of(n, p, d)?;
    check_keys(m, &["default", "variables"], p, d);
    let default = match get(m, "default") {
        Some(x) => inherit_side(x, &p.child("default"), d, Some(DEFAULT_KEYS))?,
        None => Inherit::All,
    };
    let variables = match get(m, "variables") {
        Some(x) => inherit_side(x, &p.child("variables"), d, None)?,
        None => Inherit::All,
    };
    Some((default, variables))
}

fn parallel(n: &Node, p: &Path, d: &mut Diags) -> Option<Parallel> {
    match &n.value {
        Value::Int(i) => {
            let ok = u32::try_from(*i)
                .ok()
                .filter(|c| (MIN_PARALLEL..=MAX_PARALLEL).contains(c));
            if ok.is_none() {
                d.error(
                    p,
                    Some(n.loc),
                    format!("config should be an integer from {MIN_PARALLEL} to {MAX_PARALLEL}"),
                );
            }
            ok.map(Parallel::Count)
        }
        Value::Map(m) => {
            check_keys(m, &["matrix"], p, d);
            let mp = p.child("matrix");
            let Some(mx) = get(m, "matrix") else {
                d.error(p, Some(n.loc), "config requires `matrix`");
                return None;
            };
            let Some(entries) = mx.as_seq() else {
                d.error(&mp, Some(mx.loc), "config should be an array of hashes");
                return None;
            };
            let mut out = Vec::new();
            let mut total: usize = 0;
            for (i, e) in entries.iter().enumerate() {
                let ep = mp.index(i);
                let Some(em) = e.as_map() else {
                    d.error(&ep, Some(e.loc), "config should be a hash");
                    return None;
                };
                if em.is_empty() {
                    d.error(&ep, Some(e.loc), "config requires at least 1 items");
                    return None;
                }
                let mut vars = Vec::new();
                let mut combos: usize = 1;
                for (k, v) in em.iter() {
                    if let Err(err) = validate_key(&k.name) {
                        d.error(&ep.child(&k.name), Some(k.loc), err.to_string());
                        return None;
                    }
                    let values: Vec<String> = match &v.value {
                        Value::Seq(items) => {
                            let mut vs = Vec::new();
                            for it in items {
                                match &it.value {
                                    Value::Map(_) => {
                                        d.error(
                                            &ep.child(&k.name),
                                            Some(it.loc),
                                            "matrix value aliases are not supported in BiGit",
                                        );
                                        return None;
                                    }
                                    _ => {
                                        match it.scalar_text() {
                                            Some(s) => vs.push(s),
                                            None => {
                                                d.error(&ep.child(&k.name), Some(it.loc), "config should be a string or an array of strings");
                                                return None;
                                            }
                                        }
                                    }
                                }
                            }
                            vs
                        }
                        _ => match v.scalar_text() {
                            Some(s) => vec![s],
                            None => {
                                d.error(
                                    &ep.child(&k.name),
                                    Some(v.loc),
                                    "config should be a string or an array of strings",
                                );
                                return None;
                            }
                        },
                    };
                    if values.is_empty() {
                        d.error(
                            &ep.child(&k.name),
                            Some(v.loc),
                            "config requires at least one value",
                        );
                        return None;
                    }
                    combos = combos.saturating_mul(values.len());
                    vars.push((k.name.clone(), values));
                }
                total = total.saturating_add(combos);
                if total > MAX_MATRIX_JOBS {
                    d.error(
                        &mp,
                        Some(mx.loc),
                        format!("config generates too many jobs (maximum is {MAX_MATRIX_JOBS})"),
                    );
                    return None;
                }
                out.push(vars);
            }
            Some(Parallel::Matrix(out))
        }
        _ => {
            d.error(p, Some(n.loc), "config should be an integer or a hash");
            None
        }
    }
}

/// Parsed `default:` section.
#[derive(Clone, Default)]
struct Defaults {
    image: Option<Image>,
    services: Option<Vec<Service>>,
    before_script: Option<Vec<String>>,
    after_script: Option<Vec<String>>,
    cache: Option<Vec<Cache>>,
    artifacts: Option<Artifacts>,
    tags: Option<Vec<String>>,
    retry: Option<RetryPolicy>,
    timeout: Option<u64>,
    interruptible: Option<bool>,
}

impl Defaults {
    /// The defaults a job with `inherit:default` takes.
    fn only(&self, inherit: &Inherit) -> Defaults {
        let mut out = self.clone();
        let keep = |key: &str| inherit.allows(key);
        if !keep("image") {
            out.image = None;
        }
        if !keep("services") {
            out.services = None;
        }
        if !keep("before_script") {
            out.before_script = None;
        }
        if !keep("after_script") {
            out.after_script = None;
        }
        if !keep("cache") {
            out.cache = None;
        }
        if !keep("artifacts") {
            out.artifacts = None;
        }
        if !keep("tags") {
            out.tags = None;
        }
        if !keep("retry") {
            out.retry = None;
        }
        if !keep("timeout") {
            out.timeout = None;
        }
        if !keep("interruptible") {
            out.interruptible = None;
        }
        out
    }
}

fn tags(n: &Node, p: &Path, d: &mut Diags) -> Option<Vec<String>> {
    let t = string_list(n, p, d)?;
    if t.len() > MAX_TAGS {
        d.error(
            p,
            Some(n.loc),
            format!("config can have at most {MAX_TAGS} tags"),
        );
        return None;
    }
    Some(t)
}

fn defaults(m: &Map, p: &Path, d: &mut Diags) -> Defaults {
    check_keys(m, DEFAULT_KEYS, p, d);
    Defaults {
        image: get(m, "image").and_then(|x| image(x, &p.child("image"), d)),
        services: get(m, "services").and_then(|x| services(x, &p.child("services"), d)),
        before_script: get(m, "before_script")
            .and_then(|x| script(x, &p.child("before_script"), d)),
        after_script: get(m, "after_script").and_then(|x| script(x, &p.child("after_script"), d)),
        cache: get(m, "cache").and_then(|x| cache(x, &p.child("cache"), d)),
        artifacts: get(m, "artifacts").and_then(|x| artifacts(x, &p.child("artifacts"), d)),
        tags: get(m, "tags").and_then(|x| tags(x, &p.child("tags"), d)),
        retry: get(m, "retry").and_then(|x| retry(x, &p.child("retry"), d)),
        timeout: get(m, "timeout")
            .and_then(|x| duration(x, &p.child("timeout"), d, MAX_TIMEOUT_SECS)),
        interruptible: get(m, "interruptible")
            .and_then(|x| boolean(x, &p.child("interruptible"), d)),
    }
}

/// A job before `parallel` expansion.
struct RawJob {
    job: Job,
    parallel: Option<Parallel>,
}

#[allow(clippy::too_many_lines)]
fn job(
    name: &str,
    m: &Map,
    loc: Location,
    defs: &Defaults,
    stages: &[String],
    opts: &ParseOptions,
    d: &mut Diags,
) -> Option<RawJob> {
    let p = Path::job(name);
    if name.len() > MAX_NAME_BYTES {
        d.error(
            &p,
            Some(loc),
            format!("name is too long (maximum is {MAX_NAME_BYTES} characters)"),
        );
        return None;
    }
    check_keys(m, JOB_KEYS, &p, d);
    let errors_before = d.error_count();
    let (inherit_default, inherit_variables) = get(m, "inherit")
        .and_then(|x| inherit(x, &p.child("inherit"), d))
        .unwrap_or_default();
    let inherited;
    let defs = if inherit_default == Inherit::All {
        defs
    } else {
        inherited = defs.only(&inherit_default);
        &inherited
    };
    let mut ok = true;
    let mut need_ok = |r: Option<()>| {
        if r.is_none() {
            ok = false;
        }
    };

    let script_v = match get(m, "script") {
        Some(x) => script(x, &p.child("script"), d),
        None => {
            d.error(
                &p,
                Some(loc),
                "config should implement the `script:` keyword",
            );
            None
        }
    };
    if script_v.as_ref().is_some_and(Vec::is_empty) {
        d.error(&p.child("script"), Some(loc), "config can't be blank");
        need_ok(None);
    }
    need_ok(script_v.as_ref().map(|_| ()));

    let stage = match get(m, "stage") {
        Some(x) => name_string(x, &p.child("stage"), d),
        None => Some("test".to_owned()),
    };
    let stage_index = stage.as_ref().and_then(|s| {
        let idx = stages.iter().position(|x| x == s);
        if idx.is_none() {
            d.error(
                &p,
                Some(loc),
                format!(
                    "chosen stage `{s}` does not exist; available stages are {}",
                    stages.join(", ")
                ),
            );
        }
        idx
    });
    need_ok(stage_index.map(|_| ()));

    let has_rules = m.contains("rules");
    for k in ["only", "except", "start_in"] {
        if has_rules && m.contains(k) {
            d.error(
                &p,
                Some(loc),
                format!("config key may not be used with `rules`: {k}"),
            );
            need_ok(None);
        }
    }

    let when = match get(m, "when") {
        None => When::OnSuccess,
        Some(x) => match x.as_str().and_then(When::parse) {
            Some(w) => w,
            None => {
                d.error(&p.child("when"), Some(x.loc), "config should be one of: on_success, on_failure, always, manual, delayed, never");
                need_ok(None);
                When::OnSuccess
            }
        },
    };
    let start_in = match get(m, "start_in") {
        Some(x) => {
            if when != When::Delayed {
                d.error(
                    &p.child("start_in"),
                    Some(x.loc),
                    "config can only be used with `when: delayed`",
                );
                need_ok(None);
            }
            duration(x, &p.child("start_in"), d, MAX_START_IN_SECS)
        }
        None => None,
    };
    if when == When::Delayed && get(m, "start_in").is_none() {
        d.error(
            &p,
            Some(loc),
            "config requires `start_in` with `when: delayed`",
        );
        need_ok(None);
    }

    let (allow_failure_set, allow_failure, exit_codes) = match get(m, "allow_failure") {
        None => (false, when == When::Manual, Vec::new()),
        Some(x) => match &x.value {
            Value::Bool(b) => (true, *b, Vec::new()),
            Value::Map(am) => {
                let ap = p.child("allow_failure");
                check_keys(am, &["exit_codes"], &ap, d);
                let codes = match get(am, "exit_codes").map(|c| &c.value) {
                    Some(Value::Int(i)) => i32::try_from(*i).ok().map(|c| vec![c]),
                    Some(Value::Seq(items)) => items
                        .iter()
                        .map(|it| match it.value {
                            Value::Int(i) => i32::try_from(i).ok(),
                            _ => None,
                        })
                        .collect::<Option<Vec<i32>>>(),
                    _ => None,
                };
                match codes {
                    Some(c) if !c.is_empty() => (true, false, c),
                    _ => {
                        d.error(
                            &ap.child("exit_codes"),
                            Some(x.loc),
                            "config should be an integer or an array of integers",
                        );
                        need_ok(None);
                        (true, false, Vec::new())
                    }
                }
            }
            _ => {
                d.error(
                    &p.child("allow_failure"),
                    Some(x.loc),
                    "config should be a boolean value or a hash with `exit_codes`",
                );
                need_ok(None);
                (false, false, Vec::new())
            }
        },
    };

    let executor = match get(m, "executor") {
        None => Executor::Default,
        Some(x) => match x.as_str() {
            Some("agent") if opts.allow_agent_executor => Executor::Agent,
            Some("agent") => {
                d.error(&p.child("executor"), Some(x.loc), "`executor: agent` is reserved for BiGit AI tasks and is disabled for pipeline YAML");
                need_ok(None);
                Executor::Default
            }
            _ => {
                d.error(
                    &p.child("executor"),
                    Some(x.loc),
                    "config should be `agent`",
                );
                need_ok(None);
                Executor::Default
            }
        },
    };

    let environment = match get(m, "environment") {
        None => None,
        Some(x) => match &x.value {
            Value::Str(_) => name_string(x, &p.child("environment"), d),
            Value::Map(em) => {
                for (k, _) in em.iter() {
                    if k.name != "name" {
                        d.warning(&p.child("environment").child(&k.name), Some(k.loc), format!("`environment:{}` is not supported in BiGit and is ignored (only `name`)", k.name));
                    }
                }
                match get(em, "name") {
                    Some(nm) => name_string(nm, &p.child("environment").child("name"), d),
                    None => {
                        d.error(
                            &p.child("environment"),
                            Some(x.loc),
                            "config requires `name`",
                        );
                        None
                    }
                }
            }
            _ => {
                d.error(
                    &p.child("environment"),
                    Some(x.loc),
                    "config should be a string or a hash",
                );
                None
            }
        },
    };

    let coverage = match get(m, "coverage") {
        None => None,
        Some(x) => {
            match x.as_str() {
                Some(s) if Pattern::is_literal(s) => match Pattern::parse_literal(s) {
                    Ok(_) => Some(s.to_owned()),
                    Err(e) => {
                        d.error(&p.child("coverage"), Some(x.loc), e.to_string());
                        None
                    }
                },
                _ => {
                    d.error(&p.child("coverage"), Some(x.loc), "config should be a regular expression in slashes, e.g. /Coverage: (\\d+)%/");
                    None
                }
            }
        }
    };

    let rules_v = get(m, "rules").and_then(|x| {
        let r = rules(x, &p.child("rules"), d, RuleKind::Job);
        if r.is_none() {
            ok = false;
        }
        r
    });

    let parallel_v = get(m, "parallel").and_then(|x| parallel(x, &p.child("parallel"), d));

    let job = Job {
        name: name.to_owned(),
        base_name: name.to_owned(),
        node: None,
        matrix_variables: Vec::new(),
        stage: stage.unwrap_or_default(),
        stage_index: stage_index.unwrap_or(0),
        image: match get(m, "image") {
            Some(x) => image(x, &p.child("image"), d),
            None => defs.image.clone(),
        },
        services: match get(m, "services") {
            Some(x) => services(x, &p.child("services"), d).unwrap_or_default(),
            None => defs.services.clone().unwrap_or_default(),
        },
        before_script: match get(m, "before_script") {
            Some(x) => script(x, &p.child("before_script"), d).unwrap_or_default(),
            None => defs.before_script.clone().unwrap_or_default(),
        },
        script: script_v.unwrap_or_default(),
        after_script: match get(m, "after_script") {
            Some(x) => script(x, &p.child("after_script"), d).unwrap_or_default(),
            None => defs.after_script.clone().unwrap_or_default(),
        },
        variables: get(m, "variables")
            .and_then(|x| variables(x, &p.child("variables"), d, false))
            .unwrap_or_default(),
        rules: rules_v,
        only: get(m, "only").and_then(|x| ref_policy(x, &p.child("only"), d)),
        except: get(m, "except").and_then(|x| ref_policy(x, &p.child("except"), d)),
        when,
        start_in,
        allow_failure_set,
        allow_failure,
        allow_failure_exit_codes: exit_codes,
        retry: match get(m, "retry") {
            Some(x) => retry(x, &p.child("retry"), d).unwrap_or_default(),
            None => defs.retry.clone().unwrap_or_default(),
        },
        timeout: match get(m, "timeout") {
            Some(x) => duration(x, &p.child("timeout"), d, MAX_TIMEOUT_SECS),
            None => defs.timeout,
        },
        tags: match get(m, "tags") {
            Some(x) => tags(x, &p.child("tags"), d).unwrap_or_default(),
            None => defs.tags.clone().unwrap_or_default(),
        },
        needs: get(m, "needs").and_then(|x| needs(x, &p.child("needs"), d)),
        dependencies: get(m, "dependencies")
            .and_then(|x| string_list(x, &p.child("dependencies"), d)),
        artifacts: match get(m, "artifacts") {
            Some(x) => artifacts(x, &p.child("artifacts"), d),
            None => defs.artifacts.clone(),
        },
        cache: match get(m, "cache") {
            Some(x) => cache(x, &p.child("cache"), d).unwrap_or_default(),
            None => defs.cache.clone().unwrap_or_default(),
        },
        interruptible: match get(m, "interruptible") {
            Some(x) => boolean(x, &p.child("interruptible"), d).unwrap_or(false),
            None => defs.interruptible.unwrap_or(false),
        },
        resource_group: get(m, "resource_group")
            .and_then(|x| name_string(x, &p.child("resource_group"), d)),
        coverage,
        environment,
        inherit_variables,
        executor,
        location: None,
    };
    if !ok || d.error_count() > errors_before {
        return None;
    }
    Some(RawJob {
        job,
        parallel: parallel_v,
    })
}

type Parsed = (Vec<String>, Vec<YamlVariable>, Option<Workflow>, Vec<Job>);

#[allow(clippy::too_many_lines)]
fn parse_root(root: &Map, opts: &ParseOptions, d: &mut Diags) -> Parsed {
    // stages
    let mut stages: Vec<String> = vec![".pre".into()];
    match get(root, "stages") {
        None => stages.extend(["build", "test", "deploy"].map(String::from)),
        Some(x) => {
            if let Some(list) = string_list(x, &Path::key("stages"), d) {
                let mut seen = HashSet::new();
                for s in list {
                    if s == ".pre" || s == ".post" {
                        continue;
                    }
                    if s.trim().is_empty() || s.len() > MAX_NAME_BYTES {
                        d.error(
                            &Path::key("stages"),
                            Some(x.loc),
                            "config should be an array of non-empty strings",
                        );
                        continue;
                    }
                    if !seen.insert(s.clone()) {
                        d.error(
                            &Path::key("stages"),
                            Some(x.loc),
                            format!("config contains the stage `{s}` more than once"),
                        );
                        continue;
                    }
                    stages.push(s);
                }
            }
        }
    }
    stages.push(".post".into());

    let variables_v = get(root, "variables")
        .and_then(|x| variables(x, &Path::key("variables"), d, true))
        .unwrap_or_default();

    let workflow = get(root, "workflow").and_then(|x| {
        let wp = Path::key("workflow");
        let wm = map_of(x, &wp, d)?;
        check_keys(wm, &["rules", "name", "auto_cancel"], &wp, d);
        if wm.contains("auto_cancel") {
            d.error(
                &wp.child("auto_cancel"),
                None,
                "uses `workflow:auto_cancel`, which is not supported in BiGit",
            );
        }
        Some(Workflow {
            name: get(wm, "name").and_then(|n| {
                let s = string(n, &wp.child("name"), d)?;
                if s.len() > 255 {
                    d.error(
                        &wp.child("name"),
                        Some(n.loc),
                        "config is too long (maximum is 255 characters)",
                    );
                    return None;
                }
                Some(s)
            }),
            rules: get(wm, "rules")
                .and_then(|r| rules(r, &wp.child("rules"), d, RuleKind::Workflow)),
        })
    });

    let defs = match get(root, "default") {
        Some(x) => map_of(x, &Path::key("default"), d)
            .map(|m| defaults(m, &Path::key("default"), d))
            .unwrap_or_default(),
        None => Defaults::default(),
    };
    // GitLab's deprecated globals (`image`, `services`, `cache`, `before_script`,
    // `after_script`) set the same `default` key. A hash with a `script` is a job of that name.
    let is_global = |name: &str, v: &Node| {
        DEPRECATED_GLOBALS.contains(&name) && !v.as_map().is_some_and(|m| m.contains("script"))
    };
    let mut defs = defs;
    for (k, v) in root.iter() {
        let name = k.name.as_str();
        if !is_global(name, v) || v.value == Value::Null {
            continue;
        }
        let in_default = get(root, "default")
            .and_then(Node::as_map)
            .is_some_and(|m| m.contains(name));
        if in_default {
            d.error(
                &Path::key(name),
                Some(k.loc),
                format!("`{name}` is defined in top-level and `default:` entry"),
            );
            continue;
        }
        let p = Path::key(name);
        match name {
            "image" => defs.image = image(v, &p, d),
            "services" => defs.services = services(v, &p, d),
            "cache" => defs.cache = cache(v, &p, d),
            "before_script" => defs.before_script = script(v, &p, d),
            _ => defs.after_script = script(v, &p, d),
        }
    }

    let mut raw_jobs = Vec::new();
    let mut visible = 0usize;
    for (k, v) in root.iter() {
        let name = k.name.as_str();
        if ROOT_KEYWORDS.contains(&name) || name.starts_with('.') || is_global(name, v) {
            continue;
        }
        if name == "types" {
            d.error(
                &Path::key("types"),
                Some(k.loc),
                "`types` is not supported; use `stages`",
            );
            continue;
        }
        if name == "spec" {
            d.error(
                &Path::key("spec"),
                Some(k.loc),
                "uses `spec:` (CI inputs), which is not supported in BiGit",
            );
            continue;
        }
        let Some(jm) = v.as_map() else {
            d.error(&Path::job(name), Some(k.loc), "config should be a hash");
            continue;
        };
        visible += 1;
        if visible > MAX_JOBS {
            d.error(
                &Path::root(),
                Some(k.loc),
                format!("too many jobs (maximum is {MAX_JOBS})"),
            );
            break;
        }
        if let Some(mut rj) = job(name, jm, k.loc, &defs, &stages, opts, d) {
            rj.job.location = Some(crate::diag::SourceLocation {
                file: d
                    .file_names()
                    .get(usize::from(k.loc.file))
                    .cloned()
                    .unwrap_or_default(),
                line: k.loc.line,
                column: k.loc.column,
            });
            raw_jobs.push((rj, k.loc));
        }
    }
    if visible == 0 && !d.has_errors() {
        d.error(
            &Path::root(),
            None,
            "jobs config should contain at least one visible job",
        );
    }

    let jobs = expand_and_check(raw_jobs, &stages, workflow.as_ref(), d);
    (stages, variables_v, workflow, jobs)
}

/// GitLab's label for a matrix value in a job name.
fn matrix_name(base: &str, values: &[&str]) -> String {
    format!("{base}: [{}]", values.join(", "))
}

fn expand_matrix(entries: &[Vec<(String, Vec<String>)>]) -> Vec<Vec<(String, String)>> {
    let mut out = Vec::new();
    for entry in entries {
        let mut combos: Vec<Vec<(String, String)>> = vec![Vec::new()];
        for (k, values) in entry {
            let mut next = Vec::with_capacity(combos.len() * values.len());
            for c in &combos {
                for v in values {
                    let mut c2 = c.clone();
                    c2.push((k.clone(), v.clone()));
                    next.push(c2);
                }
            }
            combos = next;
        }
        out.extend(combos);
    }
    out
}

#[allow(clippy::too_many_lines)]
fn expand_and_check(
    raw: Vec<(RawJob, Location)>,
    stages: &[String],
    workflow: Option<&Workflow>,
    d: &mut Diags,
) -> Vec<Job> {
    // 1. parallel / matrix expansion
    let mut jobs: Vec<(Job, Location)> = Vec::new();
    let mut instances: HashMap<String, Vec<String>> = HashMap::new();
    for (rj, loc) in raw {
        match &rj.parallel {
            None => jobs.push((rj.job, loc)),
            Some(Parallel::Count(n)) => {
                let mut names = Vec::new();
                for i in 1..=*n {
                    let mut j = rj.job.clone();
                    j.name = format!("{} {i}/{n}", rj.job.base_name);
                    j.node = Some((i, *n));
                    names.push(j.name.clone());
                    jobs.push((j, loc));
                }
                instances.insert(rj.job.base_name.clone(), names);
            }
            Some(Parallel::Matrix(entries)) => {
                let combos = expand_matrix(entries);
                let total = u32::try_from(combos.len()).unwrap_or(u32::MAX);
                let mut names = Vec::new();
                let mut seen = HashSet::new();
                for (i, combo) in combos.into_iter().enumerate() {
                    let labels: Vec<&str> = combo.iter().map(|(_, v)| v.as_str()).collect();
                    let name = matrix_name(&rj.job.base_name, &labels);
                    if !seen.insert(name.clone()) {
                        d.error(
                            &Path::job(&rj.job.base_name)
                                .child("parallel")
                                .child("matrix"),
                            Some(loc),
                            format!(
                                "config generates duplicate job names: {}",
                                &name[rj.job.base_name.len() + 2..]
                            ),
                        );
                        continue;
                    }
                    let mut j = rj.job.clone();
                    j.name = name.clone();
                    j.node = Some((u32::try_from(i + 1).unwrap_or(u32::MAX), total));
                    j.matrix_variables = combo
                        .into_iter()
                        .map(|(key, value)| YamlVariable {
                            key,
                            value,
                            description: None,
                            expand: true,
                        })
                        .collect();
                    names.push(name);
                    jobs.push((j, loc));
                }
                instances.insert(rj.job.base_name.clone(), names);
            }
        }
    }
    if jobs.len() > MAX_JOBS {
        d.error(
            &Path::root(),
            None,
            format!("too many jobs after `parallel` expansion (maximum is {MAX_JOBS})"),
        );
        return Vec::new();
    }
    let mut by_name: HashMap<String, usize> = HashMap::with_capacity(jobs.len());
    for (i, (j, loc)) in jobs.iter().enumerate() {
        if by_name.insert(j.name.clone(), i).is_some() {
            d.error(
                &Path::job(&j.name),
                Some(*loc),
                format!(
                    "job name `{}` is defined more than once (after `parallel` expansion)",
                    j.name
                ),
            );
        }
    }

    // 2. needs and dependencies
    let stage_of: Vec<usize> = jobs.iter().map(|(j, _)| j.stage_index).collect();
    for (job, loc) in jobs.iter_mut() {
        let loc = *loc;
        let name = job.name.clone();
        let p = Path::job(&name);
        let stage = job.stage_index;
        if let Some(needs) = job.needs.clone() {
            let mut expanded: Vec<Need> = Vec::new();
            for n in needs {
                let targets: Vec<String> = match instances.get(&n.job) {
                    Some(list) => list.clone(),
                    None => vec![n.job.clone()],
                };
                for t in targets {
                    match by_name.get(&t) {
                        None if n.optional => {}
                        None => d.error(
                            &p.child("needs"),
                            Some(loc),
                            format!("{name} job: undefined need: {t}"),
                        ),
                        Some(&ti) => {
                            if stage_of[ti] > stage {
                                d.error(&p.child("needs"), Some(loc), format!("{name} job: need {t} is not defined in current or prior stages"));
                            } else if !expanded.iter().any(|e| e.job == t) {
                                expanded.push(Need {
                                    job: t,
                                    artifacts: n.artifacts,
                                    optional: n.optional,
                                });
                            }
                        }
                    }
                }
            }
            if expanded.len() > MAX_NEEDS {
                d.error(
                    &p.child("needs"),
                    Some(loc),
                    format!(
                        "{name}: one job can only need {MAX_NEEDS} others, but you have listed {}",
                        expanded.len()
                    ),
                );
            }
            job.needs = Some(expanded);
        }
        if let Some(deps) = job.dependencies.clone() {
            let mut expanded = Vec::new();
            for dep in deps {
                let targets: Vec<String> = match instances.get(&dep) {
                    Some(list) => list.clone(),
                    None => vec![dep.clone()],
                };
                for t in targets {
                    match by_name.get(&t) {
                        None => d.error(
                            &p.child("dependencies"),
                            Some(loc),
                            format!("{name} job: undefined dependency: {t}"),
                        ),
                        Some(&ti) => {
                            if stage_of[ti] > stage {
                                d.error(&p.child("dependencies"), Some(loc), format!("{name} job: dependency {t} is not defined in current or prior stages"));
                            } else if let Some(needs) = &job.needs {
                                if !needs.iter().any(|n| n.job == t) {
                                    d.error(
                                        &p.child("dependencies"),
                                        Some(loc),
                                        format!(
                                            "{name} job: dependency {t} should be part of needs"
                                        ),
                                    );
                                }
                                expanded.push(t);
                            } else {
                                expanded.push(t);
                            }
                        }
                    }
                }
            }
            job.dependencies = Some(expanded);
        }
    }

    // 3. cycles in needs (Kahn's algorithm)
    if !d.has_errors() {
        let n = jobs.len();
        let mut indegree = vec![0usize; n];
        let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, (j, _)) in jobs.iter().enumerate() {
            for need in j.needs.iter().flatten() {
                if let Some(&t) = by_name.get(&need.job) {
                    indegree[i] += 1;
                    dependents[t].push(i);
                }
            }
        }
        let mut queue: Vec<usize> = (0..n).filter(|&i| indegree[i] == 0).collect();
        let mut visited = 0;
        while let Some(i) = queue.pop() {
            visited += 1;
            for &k in &dependents[i] {
                indegree[k] -= 1;
                if indegree[k] == 0 {
                    queue.push(k);
                }
            }
        }
        if visited != n {
            d.error(
                &Path::root(),
                None,
                "The pipeline has circular dependencies",
            );
        }
    }

    // 4. GitLab's warning for rules:when without workflow:rules
    let has_workflow_rules = workflow.is_some_and(|w| w.rules.is_some());
    if !has_workflow_rules {
        for (j, loc) in &jobs {
            if j.node.is_some_and(|(i, _)| i > 1) {
                continue;
            }
            if let Some(last) = j.rules.as_ref().and_then(|r| r.last()) {
                let only_when = last.if_expr.is_none()
                    && last.changes.is_none()
                    && last.exists.is_none()
                    && last.start_in.is_none()
                    && last.allow_failure.is_none()
                    && last.variables.is_empty();
                if only_when && last.when.is_some_and(|w| w != When::Never) {
                    d.warning(
                        &Path::job(&j.base_name).child("rules"),
                        Some(*loc),
                        "may allow multiple pipelines to run for a single action due to `rules:when` clause with no `workflow:rules`",
                    );
                }
            }
        }
    }
    let _ = stages;
    jobs.into_iter().map(|(j, _)| j).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_expansion_order() {
        let combos = expand_matrix(&[vec![
            ("A".into(), vec!["1".into(), "2".into()]),
            ("B".into(), vec!["x".into(), "y".into()]),
        ]]);
        let names: Vec<String> = combos
            .iter()
            .map(|c| {
                matrix_name(
                    "job",
                    &c.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>(),
                )
            })
            .collect();
        assert_eq!(
            names,
            ["job: [1, x]", "job: [1, y]", "job: [2, x]", "job: [2, y]"]
        );
    }
}

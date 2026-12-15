//! Pipeline planning: from a validated [`Config`] and a [`PipelineContext`] to the concrete
//! stages and jobs the server persists (CI_SPEC §4 "Create").
//!
//! Order of evaluation (GitLab's): `workflow:rules` → job `rules` (or `only`/`except`) per
//! expanded job → `needs` checks against the jobs that remain → empty-pipeline checks.

use serde::{Deserialize, Serialize};

use crate::config::{
    Artifacts, Cache, Config, Executor, Image, Inherit, Need, RefPolicy, RetryPolicy, Service, When,
};
use crate::predefined::{self, PipelineInfo, RefKind};
use crate::rules::{RefContext, RepoQuery, except_matches, first_match, only_matches};
use crate::vars::{Scope, Variable, VariableSet, expand};

/// Everything the planner needs besides the configuration.
pub struct PipelineContext<'a> {
    /// Pipeline facts (source, ref, commit, project, MR); used for predefined variables.
    pub info: &'a PipelineInfo,
    /// Instance-level CI variables.
    pub instance_variables: &'a [Variable],
    /// Group-level CI variables, root group first.
    pub group_variables: &'a [Variable],
    /// Project-level CI variables.
    pub project_variables: &'a [Variable],
    /// Schedule, trigger or manual-run variables (highest precedence).
    pub pipeline_variables: &'a [Variable],
    /// Changed paths and file existence for `rules:changes` / `rules:exists`.
    pub repo: &'a dyn RepoQuery,
}

/// Why no pipeline is created.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// A `workflow:rules` rule with `when: never` matched.
    WorkflowRuleNever,
    /// `workflow:rules` exists and no rule matched.
    NoWorkflowRuleMatched,
    /// Rules removed every job.
    NoJobs,
    /// Only `.pre`/`.post` jobs remain.
    OnlyPrePostJobs,
}

impl SkipReason {
    /// A user-facing explanation (GitLab's wording).
    pub fn message(self) -> &'static str {
        match self {
            SkipReason::WorkflowRuleNever | SkipReason::NoWorkflowRuleMatched => {
                "Pipeline filtered out by workflow rules."
            }
            SkipReason::NoJobs => {
                "Pipeline will not run for the selected trigger. The rules configuration prevented any jobs from being added to the pipeline."
            }
            SkipReason::OnlyPrePostJobs => {
                "Pipeline needs a stage other than .pre and .post to run."
            }
        }
    }
}

/// A stage of a planned pipeline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedStage {
    /// Name.
    pub name: String,
    /// 0-based position (`ci_stages.position`, the job's `stage_idx`).
    pub position: u32,
}

/// A job ready to be persisted (`ci_jobs` row plus its `spec` JSON).
///
/// The whole struct serializes to the `spec` column; nothing in it is secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedJob {
    /// Name (`build`, `test 1/3`, `deploy: [aws]`).
    pub name: String,
    /// Stage name.
    pub stage: String,
    /// Position of the stage in [`Plan::stages`].
    pub stage_position: u32,
    /// Resolved `when` (never `never`).
    pub when: When,
    /// Delay for `when: delayed`, in seconds.
    pub start_in: Option<u64>,
    /// Failure does not fail the pipeline.
    pub allow_failure: bool,
    /// Exit codes for which a failure is allowed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_failure_exit_codes: Vec<i32>,
    /// `needs` restricted to jobs in this pipeline (`None`: stage scheduling).
    pub needs: Option<Vec<Need>>,
    /// Names of the jobs whose artifacts this job downloads.
    pub dependencies: Vec<String>,
    /// Runner tags (variables expanded).
    pub tags: Vec<String>,
    /// Automatic retry policy.
    pub retry: RetryPolicy,
    /// Job timeout from YAML in seconds (`None`: project/runner default).
    pub timeout: Option<u64>,
    /// Can be auto-canceled by a newer pipeline.
    pub interruptible: bool,
    /// Mutex name (variables expanded).
    pub resource_group: Option<String>,
    /// Environment name (variables expanded).
    pub environment: Option<String>,
    /// Coverage regex literal.
    pub coverage: Option<String>,
    /// Executor kind.
    pub executor: Executor,
    /// `(CI_NODE_INDEX, CI_NODE_TOTAL)`.
    pub node: Option<(u32, u32)>,
    /// Image (runner-expanded).
    pub image: Option<Image>,
    /// Services.
    pub services: Vec<Service>,
    /// `before_script`.
    pub before_script: Vec<String>,
    /// `script`.
    pub script: Vec<String>,
    /// `after_script`.
    pub after_script: Vec<String>,
    /// YAML variables in precedence order: global, workflow rule, job, matrix, job rule.
    pub variables: Vec<Variable>,
    /// Artifacts.
    pub artifacts: Option<Artifacts>,
    /// Caches.
    pub cache: Vec<Cache>,
}

impl PlannedJob {
    /// Whether a failure with `exit_code` is allowed (`allow_failure` or
    /// `allow_failure:exit_codes`).
    pub fn failure_allowed(&self, exit_code: Option<i32>) -> bool {
        self.allow_failure || exit_code.is_some_and(|c| self.allow_failure_exit_codes.contains(&c))
    }

    /// The effective timeout: the smallest of the job, project and runner limits
    /// (CI_SPEC §4.7), falling back to [`crate::limits::DEFAULT_TIMEOUT_SECS`].
    pub fn effective_timeout(&self, project_timeout: Option<u64>, runner_max: Option<u64>) -> u64 {
        [self.timeout, project_timeout, runner_max]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(crate::limits::DEFAULT_TIMEOUT_SECS)
    }
}

/// A planned pipeline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// `workflow:name` with variables expanded.
    pub name: Option<String>,
    /// Stages that have jobs, in order.
    pub stages: Vec<PlannedStage>,
    /// Jobs in stage order, then definition order.
    pub jobs: Vec<PlannedJob>,
}

/// The planner's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum PlanOutcome {
    /// Create this pipeline.
    Created(Plan),
    /// Create no pipeline.
    Skipped(SkipReason),
    /// The configuration cannot produce a pipeline for this context; GitLab creates a
    /// failed pipeline showing these errors (`ci_pipelines.yaml_errors`).
    Failed(Vec<String>),
}

fn to_set(vars: impl IntoIterator<Item = Variable>) -> VariableSet {
    vars.into_iter().collect()
}

const DEFAULT_ONLY: &[&str] = &["branches", "tags"];

/// Plans a pipeline.
#[allow(clippy::too_many_lines)]
pub fn plan(config: &Config, ctx: &PipelineContext<'_>) -> PlanOutcome {
    let info = ctx.info;
    let protected_ok = |v: &&Variable| !v.protected || info.ref_protected;
    let unscoped = |v: &&Variable| v.applies_to_environment(None);

    let predefined_set = to_set(predefined::pipeline_variables(info));
    let mut scoped = VariableSet::new();
    for group in [
        ctx.instance_variables,
        ctx.group_variables,
        ctx.project_variables,
    ] {
        scoped.extend(group.iter().filter(protected_ok).filter(unscoped).cloned());
    }
    let env_scoped: Vec<&Variable> = [
        ctx.instance_variables,
        ctx.group_variables,
        ctx.project_variables,
    ]
    .into_iter()
    .flatten()
    .filter(protected_ok)
    .filter(|v| !unscoped(v))
    .collect();
    let global_set = to_set(config.variables.iter().map(|v| v.to_variable()));
    let pipeline_set = to_set(ctx.pipeline_variables.iter().cloned());

    // workflow:rules
    let mut workflow_set = VariableSet::new();
    let has_workflow_rules = config.workflow.as_ref().is_some_and(|w| w.rules.is_some());
    if let Some(rules) = config.workflow.as_ref().and_then(|w| w.rules.as_ref()) {
        let scope = Scope::new(vec![&predefined_set, &scoped, &global_set, &pipeline_set]);
        match first_match(rules, &scope, ctx.repo) {
            Err(e) => return PlanOutcome::Failed(vec![format!("workflow:rules: {e}")]),
            Ok(None) => return PlanOutcome::Skipped(SkipReason::NoWorkflowRuleMatched),
            Ok(Some(rule)) => {
                if rule.when == Some(When::Never) {
                    return PlanOutcome::Skipped(SkipReason::WorkflowRuleNever);
                }
                workflow_set.extend(rule.variables.iter().map(|v| v.to_variable()));
            }
        }
    }
    let pipeline_scope = Scope::new(vec![
        &predefined_set,
        &scoped,
        &global_set,
        &workflow_set,
        &pipeline_set,
    ]);
    let name = config
        .workflow
        .as_ref()
        .and_then(|w| w.name.as_ref())
        .map(|n| expand(n, &pipeline_scope));

    let ref_ctx = RefContext {
        source: info.source,
        ref_name: &info.ref_name,
        is_tag: info.ref_kind == RefKind::Tag,
        project_path: &info.project.path,
    };
    let default_only = RefPolicy {
        refs: DEFAULT_ONLY.iter().map(|s| (*s).to_owned()).collect(),
        ..RefPolicy::default()
    };

    let mut errors = Vec::new();
    let mut jobs: Vec<PlannedJob> = Vec::new();
    for job in &config.jobs {
        let job_predef = to_set(predefined::job_variables(
            &job.name,
            &job.stage,
            job.node,
            job.environment.as_deref(),
        ));
        let env_set = to_set(
            env_scoped
                .iter()
                .filter(|v| v.applies_to_environment(job.environment.as_deref()))
                .map(|v| (*v).clone()),
        );
        // `inherit:variables` limits the global variables this job sees.
        let inherited_globals;
        let job_globals = if job.inherit_variables == Inherit::All {
            &global_set
        } else {
            inherited_globals = to_set(
                config
                    .variables
                    .iter()
                    .filter(|v| job.inherit_variables.allows(&v.key))
                    .map(|v| v.to_variable()),
            );
            &inherited_globals
        };
        let job_set = to_set(
            job.variables
                .iter()
                .chain(job.matrix_variables.iter())
                .map(|v| v.to_variable()),
        );
        let scope = Scope::new(vec![
            &job_predef,
            &predefined_set,
            &scoped,
            &env_set,
            job_globals,
            &workflow_set,
            &job_set,
            &pipeline_set,
        ]);

        let mut when = job.when;
        let mut allow_failure = job.allow_failure;
        let mut start_in = job.start_in;
        let mut rule_vars = VariableSet::new();
        if let Some(rules) = &job.rules {
            match first_match(rules, &scope, ctx.repo) {
                Err(e) => {
                    errors.push(format!("{}: {e}", job.name));
                    continue;
                }
                Ok(None) => continue,
                Ok(Some(rule)) => {
                    if let Some(w) = rule.when {
                        when = w;
                    }
                    if let Some(a) = rule.allow_failure {
                        allow_failure = a;
                    }
                    if rule.start_in.is_some() {
                        start_in = rule.start_in;
                    }
                    rule_vars.extend(rule.variables.iter().map(|v| v.to_variable()));
                }
            }
        } else {
            let only = match &job.only {
                Some(o) => Some(o),
                None if job.except.is_none() && !has_workflow_rules => Some(&default_only),
                None => None,
            };
            let excluded = (|| {
                if let Some(o) = only
                    && !only_matches(o, &ref_ctx, &scope, ctx.repo)?
                {
                    return Ok(true);
                }
                match &job.except {
                    Some(e) => except_matches(e, &ref_ctx, &scope, ctx.repo),
                    None => Ok(false),
                }
            })();
            match excluded {
                Err(e) => {
                    let e: String = e;
                    errors.push(format!("{}: {e}", job.name));
                    continue;
                }
                Ok(true) => continue,
                Ok(false) => {}
            }
        }
        if when == When::Never {
            continue;
        }
        if when != When::Delayed {
            start_in = None;
        }

        let mut full = Scope::new(vec![
            &job_predef,
            &predefined_set,
            &scoped,
            &env_set,
            job_globals,
            &workflow_set,
            &job_set,
        ]);
        full.push(&rule_vars);
        full.push(&pipeline_set);
        let tags = job
            .tags
            .iter()
            .map(|t| expand(t, &full))
            .filter(|t| !t.is_empty())
            .collect();
        let resource_group = job
            .resource_group
            .as_ref()
            .map(|r| expand(r, &full))
            .filter(|r| !r.is_empty());
        let environment = job
            .environment
            .as_ref()
            .map(|e| expand(e, &full))
            .filter(|e| !e.is_empty());

        let mut yaml = job_globals.clone();
        yaml.extend(workflow_set.iter().cloned());
        yaml.extend(job_set.iter().cloned());
        yaml.extend(rule_vars.into_vec());

        jobs.push(PlannedJob {
            name: job.name.clone(),
            stage: job.stage.clone(),
            stage_position: u32::try_from(job.stage_index).unwrap_or(u32::MAX),
            when,
            start_in,
            allow_failure,
            allow_failure_exit_codes: job.allow_failure_exit_codes.clone(),
            needs: job.needs.clone(),
            dependencies: job.dependencies.clone().unwrap_or_default(),
            tags,
            retry: job.retry.clone(),
            timeout: job.timeout,
            interruptible: job.interruptible,
            resource_group,
            environment,
            coverage: job.coverage.clone(),
            executor: job.executor,
            node: job.node,
            image: job.image.clone(),
            services: job.services.clone(),
            before_script: job.before_script.clone(),
            script: job.script.clone(),
            after_script: job.after_script.clone(),
            variables: yaml.into_vec(),
            artifacts: job.artifacts.clone(),
            cache: job.cache.clone(),
        });
    }
    if !errors.is_empty() {
        return PlanOutcome::Failed(errors);
    }

    // needs against the jobs that remain
    let present: std::collections::HashSet<String> = jobs.iter().map(|j| j.name.clone()).collect();
    for j in &mut jobs {
        if let Some(needs) = &mut j.needs {
            let mut kept = Vec::with_capacity(needs.len());
            for n in needs.drain(..) {
                if present.contains(&n.job) {
                    kept.push(n);
                } else if !n.optional {
                    errors.push(format!(
                        "'{}' job needs '{}' job, but '{}' does not exist in the pipeline. This might be because of the only, except, or rules keywords. To need a job that sometimes does not exist in the pipeline, use needs:optional.",
                        j.name, n.job, n.job
                    ));
                }
            }
            *needs = kept;
        }
    }
    if !errors.is_empty() {
        return PlanOutcome::Failed(errors);
    }
    if jobs.is_empty() {
        return PlanOutcome::Skipped(SkipReason::NoJobs);
    }
    if jobs.iter().all(|j| j.stage == ".pre" || j.stage == ".post") {
        return PlanOutcome::Skipped(SkipReason::OnlyPrePostJobs);
    }

    // stages that have jobs, renumbered
    let mut used: Vec<usize> = jobs.iter().map(|j| j.stage_position as usize).collect();
    used.sort_unstable();
    used.dedup();
    let stages: Vec<PlannedStage> = used
        .iter()
        .enumerate()
        .map(|(pos, &idx)| PlannedStage {
            name: config.stages[idx].clone(),
            position: u32::try_from(pos).unwrap_or(u32::MAX),
        })
        .collect();
    for j in &mut jobs {
        let pos = used
            .binary_search(&(j.stage_position as usize))
            .unwrap_or(0);
        j.stage_position = u32::try_from(pos).unwrap_or(u32::MAX);
    }
    jobs.sort_by_key(|j| j.stage_position);

    // artifact dependencies
    let snapshot: Vec<(String, u32)> = jobs
        .iter()
        .map(|j| (j.name.clone(), j.stage_position))
        .collect();
    for j in &mut jobs {
        j.dependencies = if config
            .job(&j.name)
            .and_then(|c| c.dependencies.as_ref())
            .is_some()
        {
            j.dependencies
                .iter()
                .filter(|d| present.contains(*d))
                .cloned()
                .collect()
        } else if let Some(needs) = &j.needs {
            needs
                .iter()
                .filter(|n| n.artifacts)
                .map(|n| n.job.clone())
                .collect()
        } else {
            snapshot
                .iter()
                .filter(|(_, s)| *s < j.stage_position)
                .map(|(n, _)| n.clone())
                .collect()
        };
    }

    PlanOutcome::Created(Plan { name, stages, jobs })
}

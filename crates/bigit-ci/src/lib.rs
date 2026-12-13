#![forbid(unsafe_code)]
//! BiGit CI: the `.bigit-ci.yml` front end, the pipeline planner and the job state machine.
//!
//! Everything here is pure, synchronous and deterministic: no I/O, no database, no clock.
//! Hostile input is bounded by the constants in [`limits`].
//!
//! # How the server uses this crate
//!
//! All calls are CPU work; run them inside `tokio::task::spawn_blocking`.
//!
//! - **Lint** (`POST /projects/:id/ci/lint`): [`lint::lint`] with an [`IncludeResolver`]
//!   that reads files from the repository at the requested ref (or [`NoIncludes`]). The
//!   result serializes to `{valid, errors, warnings, merged_yaml, includes, jobs}`.
//! - **Pipeline creation** (CI_SPEC §4.1–4.2): load the config file at the commit, then
//!   [`Config::load`] → [`plan::plan`] with a [`PipelineContext`] (predefined facts as
//!   [`PipelineInfo`], instance/group/project variables, pipeline variables and a
//!   [`RepoQuery`] for `rules:changes`/`rules:exists`). [`PlanOutcome::Created`] gives the
//!   stages and jobs to insert in one transaction, all `created`; serialize each
//!   [`PlannedJob`] into `ci_jobs.spec`. [`PlanOutcome::Skipped`] means no pipeline;
//!   [`PlanOutcome::Failed`] (and a failed `Config::load`) means a failed pipeline with
//!   `yaml_errors`. [`Config::wants_merge_request_pipelines`] decides MR vs branch
//!   pipelines for MR events.
//! - **Scheduling** (CI_SPEC §4.3): after creation and after every job status change,
//!   build [`JobState`]s for the pipeline's current jobs and call [`process::process`];
//!   persist the transitions and the stage/pipeline statuses. Use
//!   [`process::retry_job`], [`process::play_job`], [`process::cancel_job`],
//!   [`process::cancel_pipeline`], [`process::retry_pipeline`],
//!   [`process::should_auto_retry`], [`process::auto_cancel_superseded`] and
//!   [`process::admit_resource_groups`] for the corresponding actions.
//! - **Job payload** (CI_SPEC §5): at pick-up, assemble variables with
//!   [`vars::assemble_job_variables`] (predefined from [`predefined`], secrets from the
//!   database, YAML from the planned job) and call [`payload::build_payload`].
//!
//! Masked-value rules for the variables settings UI are in
//! [`vars::validate_masked_value`]. The streaming log masker belongs to `bigit-runner`
//! (CI_SPEC §6) and is not part of this crate.

pub mod config;
pub mod diag;
pub mod duration;
pub mod expr;
pub mod glob;
pub mod include;
pub mod limits;
pub mod lint;
pub mod payload;
pub mod plan;
pub mod predefined;
pub mod process;
pub mod rules;
pub mod status;
pub mod vars;
pub mod yaml;

pub use config::{Config, ConfigErrors, Job, ParseOptions, When};
pub use diag::{Diagnostic, Severity, SourceLocation};
pub use include::{IncludeError, IncludeRequest, IncludeResolver, NoIncludes};
pub use lint::{LintResult, lint};
pub use plan::{PipelineContext, Plan, PlanOutcome, PlannedJob, PlannedStage, SkipReason, plan};
pub use predefined::{PipelineInfo, PipelineSource};
pub use process::{JobState, ProcessResult, Transition, process};
pub use rules::{RepoQuery, StaticRepo};
pub use status::{FailureReason, Status};
pub use vars::{Variable, VariableSet};

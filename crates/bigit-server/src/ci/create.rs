//! Pipeline creation: read the configuration at the commit, plan, persist, process.
//!
//! Planning (YAML parsing, includes, `rules:changes`/`rules:exists`) runs on the blocking
//! pool through `refs::storage::run`. A configuration that cannot produce a pipeline
//! creates a failed pipeline carrying `yaml_errors` (GitLab's behaviour); `workflow:rules`
//! or an empty plan create nothing.
use super::*;
use crate::refs::storage;
use bigit_ci::{
    Config, IncludeError, IncludeRequest, IncludeResolver, ParseOptions, PipelineContext,
    PlanOutcome, RepoQuery, Variable,
    glob::{Glob, exists_in},
    predefined::{
        CommitInfo, MergeRequestInfo, PipelineInfo, PipelineSource, ProjectInfo, RefKind,
    },
};
use bigit_crypto::MasterKey;
use bigit_db::ci::settings as vars_db;
use std::{borrow::Cow, path::Path, sync::OnceLock};

/// The largest configuration file read (GitLab: 1 MiB).
const MAX_CONFIG: u64 = 1024 * 1024;
/// Changed paths considered for `rules:changes` (more: treated as "everything changed").
const MAX_CHANGED: usize = 1000;
/// Tracked files listed for `rules:exists` (GitLab's limit).
const MAX_FILES: usize = 10_000;

/// What starts a pipeline.
pub(crate) struct Trigger {
    pub(crate) project: i64,
    pub(crate) ref_name: String,
    pub(crate) tag: bool,
    pub(crate) sha: String,
    pub(crate) before_sha: Option<String>,
    pub(crate) source: PipelineSource,
    pub(crate) user: i64,
    pub(crate) mr: Option<i64>,
    pub(crate) schedule: Option<i64>,
    /// Schedule, trigger, manual-run or `ci.variable` push-option variables.
    pub(crate) variables: Vec<Variable>,
    /// `git push -o ci.skip`: create a skipped pipeline.
    pub(crate) skip: bool,
    /// Deploy jobs wait for a person (an AI chat commit, `git push -o ci.hold_deploy`).
    pub(crate) hold_deploy: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// A pipeline (possibly failed with `yaml_errors`).
    Created(i64),
    /// No pipeline: CI disabled, no configuration, workflow rules or no jobs.
    Skipped(&'static str),
}

/// CI variables of a project in precedence layers, values unsealed.
pub(crate) struct Layers {
    pub(crate) instance: Vec<Variable>,
    pub(crate) groups: Vec<Variable>,
    pub(crate) project: Vec<Variable>,
}

pub(crate) fn open_variable(key: &MasterKey, row: &vars_db::VariableRow) -> Result<Variable> {
    let plain = key
        .open_column("ci_variables", "value_enc", row.id, &row.value_enc)
        .map_err(|_| ERROR)?;
    Ok(Variable {
        key: row.key.clone(),
        value: String::from_utf8(plain).map_err(|_| ERROR)?,
        masked: row.masked,
        protected: row.protected,
        file: row.var_type == "file",
        raw: row.raw,
        environment_scope: (row.environment_scope != "*").then(|| row.environment_scope.clone()),
    })
}

/// The instance, group and project variables a job of the project may see. Protected
/// variables are dropped unless the ref is protected (SECURITY.md §7).
pub(crate) async fn layers(
    pool: &PgPool,
    project: &db::ProjectCi,
    protected: bool,
) -> Result<Layers> {
    let rows = vars_db::effective(pool, project.id, project.namespace_id)
        .await
        .map_err(internal)?;
    let key = crate::identity::master().await?;
    let mut out = Layers {
        instance: Vec::new(),
        groups: Vec::new(),
        project: Vec::new(),
    };
    for row in rows.iter().filter(|r| protected || !r.protected) {
        let v = open_variable(key, row)?;
        match row.scope_type.as_str() {
            "instance" => out.instance.push(v),
            "group" => out.groups.push(v),
            _ => out.project.push(v),
        }
    }
    Ok(out)
}

pub(crate) fn seal_pipeline_variables(
    key: &MasterKey,
    pipeline: i64,
    vars: &[Variable],
) -> Result<Vec<u8>> {
    let json = serde_json::to_vec(vars).map_err(internal)?;
    key.seal_column("ci_pipelines", "variables_enc", pipeline, &json)
        .map_err(|_| ERROR)
}

pub(crate) fn open_pipeline_variables(
    key: &MasterKey,
    pipeline: i64,
    sealed: Option<&[u8]>,
) -> Result<Vec<Variable>> {
    let Some(sealed) = sealed else {
        return Ok(Vec::new());
    };
    let plain = key
        .open_column("ci_pipelines", "variables_enc", pipeline, sealed)
        .map_err(|_| ERROR)?;
    serde_json::from_slice(&plain).map_err(internal)
}

/// `[ci skip]` / `[skip ci]` anywhere in the commit message (case-insensitive).
pub(crate) fn skip_requested(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("[ci skip]") || lower.contains("[skip ci]")
}

/// `ci.variable` push options per push (GitLab has no documented limit).
const MAX_PUSH_VARIABLES: usize = 50;

/// `git push -o ci.hold_deploy` (BGit): the push's deploy jobs become manual.
pub(crate) const HOLD_DEPLOY: &str = "ci.hold_deploy";

/// Makes the plan's deploy jobs wait for a person.
fn hold(plan: &mut bigit_ci::Plan, names: &[String]) {
    for job in &mut plan.jobs {
        if bigit_core::ai::deploys(&job.name, job.environment.as_deref(), names) {
            job.when = bigit_ci::When::Manual;
            job.start_in = None;
        }
    }
}

/// CI push options (GitLab): `ci.skip`, and `ci.variable="KEY=VALUE"` (Git hands the
/// value over without the quotes). Values are untrusted: invalid keys, values over 10 000
/// bytes and options beyond the limit are ignored; a repeated key keeps its last value.
pub(crate) fn push_ci_options(options: &[String]) -> (bool, Vec<Variable>) {
    let mut skip = false;
    let mut vars: Vec<Variable> = Vec::new();
    for o in options {
        if o == "ci.skip" {
            skip = true;
        } else if let Some((key, value)) = o
            .strip_prefix("ci.variable=")
            .and_then(|kv| kv.split_once('='))
            && bigit_ci::vars::validate_key(key).is_ok()
            && value.len() <= 10_000
        {
            vars.retain(|v| v.key != key);
            if vars.len() < MAX_PUSH_VARIABLES {
                vars.push(Variable::new(key.to_owned(), value.to_owned()));
            }
        }
    }
    (skip, vars)
}

/// Resolves `include:local` from the pipeline's commit and `include:project` from another
/// project the pipeline's user may read (same 404 for missing and hidden).
struct Includes<'a> {
    reader: &'a bigit_git::read::Reader<'a>,
    sha: String,
    own_path: String,
    default_branch: String,
    pool: PgPool,
    user: i64,
    handle: tokio::runtime::Handle,
}

fn read_file(
    reader: &bigit_git::read::Reader<'_>,
    at: &str,
    path: &str,
) -> std::result::Result<String, IncludeError> {
    let at = bigit_git::read::oid(at).map_err(|_| IncludeError::NotFound)?;
    let file = reader
        .file(at, path, MAX_CONFIG)
        .map_err(|_| IncludeError::NotFound)?;
    let content = file
        .content
        .ok_or_else(|| IncludeError::Other(format!("{path} is larger than 1 MiB")))?;
    String::from_utf8(content).map_err(|_| IncludeError::Other(format!("{path} is not UTF-8")))
}

impl IncludeResolver for Includes<'_> {
    fn load(&self, req: &IncludeRequest) -> std::result::Result<String, IncludeError> {
        let Some(project) = req.project.as_deref() else {
            return read_file(self.reader, &self.sha, &req.path);
        };
        let target = if project.eq_ignore_ascii_case(&self.own_path) {
            None
        } else {
            let row = self
                .handle
                .block_on(bigit_db::namespaces::project(
                    &self.pool,
                    self.user,
                    bigit_db::namespaces::Lookup::Path(project),
                ))
                .map_err(|_| IncludeError::Other("include lookup failed".into()))?
                .ok_or(IncludeError::NotFound)?;
            if row.level < REPORTER && row.visibility != "internal" {
                return Err(IncludeError::NotFound);
            }
            Some(row)
        };
        let resolve = |reader: &bigit_git::read::Reader<'_>, default: &str| {
            reader
                .resolve(req.git_ref.as_deref().unwrap_or(default))
                .map(|id| id.to_string())
                .map_err(|_| IncludeError::NotFound)
        };
        match target {
            None => {
                let at = resolve(self.reader, &self.default_branch)?;
                read_file(self.reader, &at, &req.path)
            }
            Some(row) => {
                let root = storage::root(row.id).map_err(|_| IncludeError::NotFound)?;
                let reader =
                    bigit_git::read::Reader::open(&root).map_err(|_| IncludeError::NotFound)?;
                let at = resolve(&reader, &row.default_branch)?;
                read_file(&reader, &at, &req.path)
            }
        }
    }
}

/// `rules:changes` and `rules:exists` against the repository, computed lazily.
struct Repo<'a> {
    root: &'a Path,
    reader: &'a bigit_git::read::Reader<'a>,
    sha: String,
    /// What `changes` compares against by default (the push's `before`, or the merge base
    /// with the MR target); `None`: no change information.
    base: Option<String>,
    changed: OnceLock<Option<Vec<String>>>,
    files: OnceLock<Vec<String>>,
}

impl Repo<'_> {
    fn diff(&self, base: &str) -> Option<Vec<String>> {
        let stats = bigit_git::diff::diff_stats(self.root, base, &self.sha, MAX_CHANGED).ok()?;
        if stats.overflow {
            return None;
        }
        let mut paths: Vec<String> = stats
            .files
            .into_iter()
            .flat_map(|f| [f.old_path, f.new_path])
            .filter(|p| !p.is_empty())
            .collect();
        paths.sort();
        paths.dedup();
        Some(paths)
    }
}

impl RepoQuery for Repo<'_> {
    fn changed_paths(
        &self,
        compare_to: Option<&str>,
    ) -> std::result::Result<Option<Cow<'_, [String]>>, String> {
        if let Some(name) = compare_to {
            let base = self
                .reader
                .resolve(name)
                .map_err(|_| format!("compare_to: {name} is not a valid ref"))?;
            return Ok(self.diff(&base.to_string()).map(Cow::Owned));
        }
        Ok(self
            .changed
            .get_or_init(|| self.base.as_deref().and_then(|b| self.diff(b)))
            .as_deref()
            .map(Cow::Borrowed))
    }
    fn file_exists(&self, glob: &Glob) -> bool {
        let files = self.files.get_or_init(|| {
            let Ok(id) = bigit_git::read::oid(&self.sha) else {
                return Vec::new();
            };
            let mut files: Vec<String> = self
                .reader
                .entries(id, "", true, 0, MAX_FILES)
                .unwrap_or_default()
                .into_iter()
                .filter(|e| e.kind != "tree")
                .map(|e| e.path)
                .collect();
            files.sort();
            files
        });
        exists_in(files, glob)
    }
}

/// The planner's result for one commit.
enum Planned {
    NoConfig,
    SkipCi,
    Outcome(PlanOutcome, CommitInfo),
    Invalid(Vec<String>),
}

struct PlanInput {
    project: db::ProjectCi,
    sha: String,
    base: Option<String>,
    info: PipelineInfo,
    layers: Layers,
    pipeline_vars: Vec<Variable>,
    user: i64,
    mr_only: bool,
    /// The push asked to skip CI (`ci.skip`).
    skip: bool,
    pool: PgPool,
}

fn plan_blocking(input: PlanInput) -> Result<(Planned, PipelineInfo)> {
    let PlanInput {
        project,
        sha,
        base,
        mut info,
        layers,
        pipeline_vars,
        user,
        mr_only,
        skip,
        pool,
    } = input;
    let root = storage::root(project.id)?;
    let reader = bigit_git::read::Reader::open(&root).map_err(|_| ERROR)?;
    let id = bigit_git::read::oid(&sha).map_err(|_| BAD)?;
    let commit = reader.commit(id).map_err(|_| BAD)?;
    let commit_info = CommitInfo {
        sha: sha.clone(),
        before_sha: info.commit.before_sha.clone(),
        message: commit.message.clone(),
        author: format!("{} <{}>", commit.author_name, commit.author_email),
        timestamp: commit.authored_at.clone(),
    };
    info.commit = commit_info.clone();
    let mut source = None;
    let mut file_name = project.ci_config_path.clone();
    for path in [project.ci_config_path.as_str(), ".gitlab-ci.yml"] {
        match reader.file(id, path, MAX_CONFIG) {
            Ok(file) => {
                let Some(content) = file.content else {
                    return Ok((
                        Planned::Invalid(vec![format!("{path} is larger than 1 MiB")]),
                        info,
                    ));
                };
                let Ok(text) = String::from_utf8(content) else {
                    return Ok((
                        Planned::Invalid(vec![format!("{path} is not valid UTF-8")]),
                        info,
                    ));
                };
                file_name = path.to_owned();
                source = Some(text);
                break;
            }
            Err(_) => continue,
        }
    }
    let Some(source) = source else {
        return Ok((Planned::NoConfig, info));
    };
    // GitLab creates a skipped pipeline; projects without CI configuration get none.
    if matches!(
        info.source,
        PipelineSource::Push | PipelineSource::MergeRequestEvent
    ) && (skip || skip_requested(&commit.message))
    {
        return Ok((Planned::SkipCi, info));
    }
    let includes = Includes {
        reader: &reader,
        sha: sha.clone(),
        own_path: project.full_path.clone(),
        default_branch: project.default_branch.clone(),
        pool,
        user,
        handle: tokio::runtime::Handle::current(),
    };
    let opts = ParseOptions {
        config_file: file_name,
        allow_agent_executor: false,
    };
    let config = match Config::load(&source, &includes, &opts) {
        Ok(c) => c,
        Err(e) => {
            let errors = e.errors.into_iter().map(|d| d.message).collect();
            return Ok((Planned::Invalid(errors), info));
        }
    };
    if mr_only && !config.wants_merge_request_pipelines() {
        return Ok((Planned::NoConfig, info));
    }
    let repo = Repo {
        root: &root,
        reader: &reader,
        sha,
        base,
        changed: OnceLock::new(),
        files: OnceLock::new(),
    };
    let ctx = PipelineContext {
        info: &info,
        instance_variables: &layers.instance,
        group_variables: &layers.groups,
        project_variables: &layers.project,
        pipeline_variables: &pipeline_vars,
        repo: &repo,
    };
    let outcome = bigit_ci::plan(&config, &ctx);
    Ok((Planned::Outcome(outcome, commit_info), info))
}

fn project_info(p: &db::ProjectCi) -> ProjectInfo {
    ProjectInfo {
        id: p.id,
        name: p.name.clone(),
        path: p.full_path.clone(),
        default_branch: Some(p.default_branch.clone()),
    }
}

/// Creates a pipeline. Idempotency of push and MR pipelines is handled by the request
/// queue (`ci_pipeline_requests`); web, API, trigger and schedule calls create one each.
pub(crate) async fn create(pool: &PgPool, t: Trigger) -> Result<Outcome> {
    let Some(project) = db::project(pool, t.project).await.map_err(internal)? else {
        return Ok(Outcome::Skipped("project not found"));
    };
    if !project.ci_enabled {
        return Ok(Outcome::Skipped("CI/CD is disabled"));
    }
    // Pushes and merge requests by bigit-bot never start pipelines: CI variables are not
    // reachable through code an agent wrote until a person runs a pipeline for it.
    if bigit_db::git::ai_bot(pool, t.user)
        .await
        .map_err(internal)?
    {
        return Ok(Outcome::Skipped("pipelines are not started for bigit-bot"));
    }
    let level =
        bigit_db::namespaces::project(pool, t.user, bigit_db::namespaces::Lookup::Id(project.id))
            .await
            .map_err(internal)?
            .map_or(0, |p| p.level);
    let access = ref_access(pool, project.id, &t.ref_name, t.tag, level).await?;
    let layers = layers(pool, &project, access.protected).await?;
    let mr = match t.mr {
        Some(id) => db::mr_info(pool, project.id, id).await.map_err(internal)?,
        None => None,
    };
    let mut base = t.before_sha.clone().filter(|b| b != bigit_core::refs::ZERO);
    if let Some(m) = &mr {
        let root = storage::root(project.id)?;
        let (target, head) = (m.target_branch.clone(), t.sha.clone());
        base = storage::run(move || {
            let reader = bigit_git::read::Reader::open(&root).map_err(|_| ERROR)?;
            let Ok(target) = reader.resolve(&target) else {
                return Ok(None);
            };
            bigit_git::compare::merge_base(&root, &target.to_string(), &head).map_err(|_| ERROR)
        })
        .await?;
    }
    let info = PipelineInfo {
        server_url: server_url(),
        registry_host: registry_host(),
        project: project_info(&project),
        project_dir: format!("/builds/{}", project.full_path),
        pipeline_id: None,
        pipeline_iid: None,
        source: t.source,
        ref_name: t.ref_name.clone(),
        ref_kind: if t.tag { RefKind::Tag } else { RefKind::Branch },
        ref_protected: access.protected,
        commit: CommitInfo {
            sha: t.sha.clone(),
            before_sha: t.before_sha.clone(),
            message: String::new(),
            author: String::new(),
            timestamp: String::new(),
        },
        merge_request: mr.as_ref().map(|m| MergeRequestInfo {
            iid: m.iid,
            source_branch: m.source_branch.clone(),
            target_branch: m.target_branch.clone(),
            diff_base_sha: base.clone(),
            title: m.title.clone(),
            labels: m.labels.clone(),
        }),
        git_depth: 20,
        git_strategy: Default::default(),
        git_submodule_strategy: Default::default(),
    };
    let input = PlanInput {
        project: project.clone(),
        sha: t.sha.clone(),
        base,
        info,
        layers,
        pipeline_vars: t.variables.clone(),
        user: t.user,
        mr_only: t.source == PipelineSource::MergeRequestEvent,
        skip: t.skip,
        pool: pool.clone(),
    };
    let (planned, mut info) = storage::run(move || plan_blocking(input)).await?;
    let new = db::NewPipeline {
        project_id: project.id,
        ref_name: &t.ref_name,
        tag: t.tag,
        sha: &t.sha,
        before_sha: t.before_sha.as_deref(),
        source: t.source.as_str(),
        mr_id: t.mr,
        schedule_id: t.schedule,
        user_id: t.user,
        protected: access.protected,
        name: None,
    };
    let (mut plan, _) = match planned {
        Planned::NoConfig => return Ok(Outcome::Skipped("no CI configuration")),
        Planned::Outcome(PlanOutcome::Skipped(reason), _) => {
            return Ok(Outcome::Skipped(reason.message()));
        }
        Planned::SkipCi => {
            let id = persist_finished(pool, &new, &mut info, "skipped", None).await?;
            return Ok(Outcome::Created(id));
        }
        Planned::Invalid(errors) | Planned::Outcome(PlanOutcome::Failed(errors), _) => {
            let text = yaml_errors(&errors);
            let id = persist_finished(pool, &new, &mut info, "failed", Some(&text)).await?;
            return Ok(Outcome::Created(id));
        }
        Planned::Outcome(PlanOutcome::Created(plan), c) => (plan, c),
    };
    if plan.jobs.is_empty() {
        return Ok(Outcome::Skipped("no jobs"));
    }
    if t.hold_deploy {
        hold(&mut plan, &project.ai_deploy_jobs);
    }
    let id = persist(pool, &new, &mut info, &plan, &t.variables).await?;
    if project.auto_cancel
        && matches!(
            t.source,
            PipelineSource::Push | PipelineSource::MergeRequestEvent
        )
    {
        super::process::auto_cancel(pool, project.id, &t.ref_name, id).await;
    }
    Ok(Outcome::Created(id))
}

fn yaml_errors(errors: &[String]) -> String {
    let mut text = errors.join("\n");
    if text.len() > 65_000 {
        let mut cut = 65_000;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
    }
    text
}

/// A pipeline that is final from the start: `failed` with configuration errors, or
/// `skipped` (`[ci skip]`, `ci.skip`). It has no stages or jobs and goes through the same
/// "pipeline finished" work as any other (commit status, email, merge requests).
async fn persist_finished(
    pool: &PgPool,
    new: &db::NewPipeline<'_>,
    info: &mut PipelineInfo,
    status: &str,
    yaml_errors: Option<&str>,
) -> Result<i64> {
    let mut tx = pool.begin().await.map_err(internal)?;
    let created = db::insert_pipeline(&mut tx, new, status, yaml_errors)
        .await
        .map_err(internal)?;
    info.pipeline_id = Some(created.id);
    info.pipeline_iid = Some(created.iid);
    set_info(&mut tx, created.id, info).await?;
    tx.commit().await.map_err(internal)?;
    tokio::spawn(super::process::finished_task(pool.clone(), created.id));
    Ok(created.id)
}

async fn set_info(conn: &mut bigit_db::PgConnection, id: i64, info: &PipelineInfo) -> Result<()> {
    let value = serde_json::to_value(info).map_err(internal)?;
    db::set_pipeline_info(conn, id, value)
        .await
        .map_err(internal)
}

async fn persist(
    pool: &PgPool,
    new: &db::NewPipeline<'_>,
    info: &mut PipelineInfo,
    plan: &bigit_ci::Plan,
    variables: &[Variable],
) -> Result<i64> {
    let key = crate::identity::master().await?;
    let mut tx = pool.begin().await.map_err(internal)?;
    let named = db::NewPipeline {
        name: plan.name.as_deref(),
        ..*new
    };
    let created = db::insert_pipeline(&mut tx, &named, "created", None)
        .await
        .map_err(internal)?;
    info.pipeline_id = Some(created.id);
    info.pipeline_iid = Some(created.iid);
    set_info(&mut tx, created.id, info).await?;
    if !variables.is_empty() {
        let sealed = seal_pipeline_variables(key, created.id, variables)?;
        db::set_pipeline_variables(&mut tx, created.id, &sealed)
            .await
            .map_err(internal)?;
    }
    let names: Vec<String> = plan.stages.iter().map(|s| s.name.clone()).collect();
    let positions: Vec<i32> = plan
        .stages
        .iter()
        .map(|s| i32::try_from(s.position).unwrap_or(i32::MAX))
        .collect();
    let stages = db::insert_stages(&mut tx, created.id, &names, &positions)
        .await
        .map_err(internal)?;
    let mut rows = Vec::with_capacity(plan.jobs.len());
    for job in &plan.jobs {
        let position = i32::try_from(job.stage_position).unwrap_or(i32::MAX);
        let stage_id = stages
            .iter()
            .find(|(p, _)| *p == position)
            .map(|(_, id)| *id)
            .ok_or(ERROR)?;
        rows.push(serde_json::json!({
            "name": job.name,
            "stage_id": stage_id,
            "stage_position": position,
            "when": job.when,
            "start_in_s": job.start_in.map(|s| i64::try_from(s).unwrap_or(i64::MAX).min(i64::from(i32::MAX))),
            "allow_failure": job.allow_failure,
            "needs": job.needs.as_ref().map(|n| n.iter().map(|x| x.job.clone()).collect::<Vec<_>>()),
            "tags": job.tags,
            "resource_group": job.resource_group,
            "interruptible": job.interruptible,
            "executor_kind": job.executor,
            "spec": job,
        }));
    }
    db::insert_jobs(
        &mut tx,
        created.id,
        new.project_id,
        new.user_id,
        new.protected,
        serde_json::Value::Array(rows),
    )
    .await
    .map_err(internal)?;
    // Processed in the same transaction: a pipeline is never seen (or left) unprocessed.
    db::lock_pipeline(&mut tx, created.id)
        .await
        .map_err(internal)?
        .ok_or(ERROR)?;
    let done = super::process::process_locked(&mut tx, created.id).await?;
    tx.commit().await.map_err(internal)?;
    super::process::after(pool, created.id, done).await;
    Ok(created.id)
}

/// Queues push and merge request pipelines for a push (called from post-receive) and
/// processes them off the push path. CI push options apply to every pipeline of the push.
pub(crate) async fn pushed(pool: &PgPool, input: &bigit_server::repository::HookInput) {
    let (skip, variables) = push_ci_options(&input.push_options);
    let hold_deploy = input.push_options.iter().any(|o| o == HOLD_DEPLOY);
    let mut requests = Vec::new();
    let mut mrs = Vec::new();
    for u in &input.updates {
        if u.new_sha == bigit_core::refs::ZERO {
            continue;
        }
        let Some((kind, name)) = bigit_core::refs::parse(&u.ref_name) else {
            continue;
        };
        if kind == "branch" {
            match db::open_mrs_for_branch(pool, input.project_id, name).await {
                Ok(ids) => mrs.extend(ids.into_iter().map(|id| (name, u, id))),
                Err(e) => tracing::warn!(error = %e, "merge request lookup failed"),
            }
        }
        requests.push(db::NewRequest {
            project_id: input.project_id,
            ref_name: name,
            tag: kind == "tag",
            sha: &u.new_sha,
            before_sha: Some(u.old_sha.as_str()),
            source: "push",
            mr_id: 0,
            user_id: input.user_id,
            skip,
            hold_deploy,
        });
    }
    for (name, u, id) in &mrs {
        requests.push(db::NewRequest {
            project_id: input.project_id,
            ref_name: name,
            tag: false,
            sha: &u.new_sha,
            before_sha: Some(u.old_sha.as_str()),
            source: "merge_request_event",
            mr_id: *id,
            user_id: input.user_id,
            skip,
            hold_deploy,
        });
    }
    if requests.is_empty() {
        return;
    }
    match enqueue(pool, &requests, &variables).await {
        Ok(()) => {
            tokio::spawn(drain_task(pool.clone()));
        }
        Err(status) => tracing::error!(status = status.as_u16(), "pipeline request not queued"),
    }
    // A push to an MR's source branch cancels its "merge when pipeline succeeds".
    for (_, _, id) in &mrs {
        super::process::cancel_auto_merge(pool, *id, input.user_id, "canceled_by_push").await;
    }
}

/// Queues the requests with their sealed push-option variables in one transaction.
async fn enqueue(pool: &PgPool, requests: &[db::NewRequest<'_>], vars: &[Variable]) -> Result<()> {
    let mut tx = pool.begin().await.map_err(internal)?;
    let ids = db::enqueue(&mut tx, requests).await.map_err(internal)?;
    if !vars.is_empty() {
        let key = crate::identity::master().await?;
        let json = serde_json::to_vec(vars).map_err(internal)?;
        for id in ids {
            let sealed = key
                .seal_column("ci_pipeline_requests", "variables_enc", id, &json)
                .map_err(|_| ERROR)?;
            db::set_request_variables(&mut tx, id, &sealed)
                .await
                .map_err(internal)?;
        }
    }
    tx.commit().await.map_err(internal)
}

async fn request_variables(id: i64, sealed: Option<&[u8]>) -> Result<Vec<Variable>> {
    let Some(sealed) = sealed else {
        return Ok(Vec::new());
    };
    let key = crate::identity::master().await?;
    let plain = key
        .open_column("ci_pipeline_requests", "variables_enc", id, sealed)
        .map_err(|_| ERROR)?;
    serde_json::from_slice(&plain).map_err(internal)
}

fn drain_task(pool: PgPool) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move { drain(&pool).await })
}

/// Processes queued creation requests until none is due.
pub(crate) async fn drain(pool: &PgPool) {
    loop {
        let batch = match db::claim_requests(pool, 10).await {
            Ok(b) if !b.is_empty() => b,
            Ok(_) => return,
            Err(e) => {
                tracing::warn!(error = %e, "pipeline requests unavailable");
                return;
            }
        };
        for r in batch {
            let variables = match request_variables(r.id, r.variables_enc.as_deref()).await {
                Ok(v) => v,
                Err(status) => {
                    tracing::warn!(
                        request = r.id,
                        status = status.as_u16(),
                        "push option variables unreadable"
                    );
                    Vec::new()
                }
            };
            let trigger = Trigger {
                project: r.project_id,
                ref_name: r.ref_name.clone(),
                tag: r.tag,
                sha: r.sha.clone(),
                before_sha: r.before_sha.clone(),
                source: if r.source == "merge_request_event" {
                    PipelineSource::MergeRequestEvent
                } else {
                    PipelineSource::Push
                },
                user: r.user_id,
                mr: (r.mr_id > 0).then_some(r.mr_id),
                schedule: None,
                variables,
                skip: r.skip,
                hold_deploy: r.hold_deploy,
            };
            let (pipeline, done) = match create(pool, trigger).await {
                Ok(Outcome::Created(id)) => (Some(id), true),
                Ok(Outcome::Skipped(_)) => (None, true),
                Err(status) => {
                    tracing::warn!(
                        request = r.id,
                        status = status.as_u16(),
                        "pipeline creation failed"
                    );
                    (None, false)
                }
            };
            if let Err(e) = db::finish_request(pool, r.id, pipeline, done).await {
                tracing::warn!(error = %e, "pipeline request not updated");
            }
        }
    }
}

/// CI lint: `content`, or the project's configuration at `sha`, with includes resolved as
/// the pipeline would resolve them for `user`.
pub(crate) async fn lint(
    pool: &PgPool,
    project: &db::ProjectCi,
    user: i64,
    sha: String,
    content: Option<String>,
) -> Result<bigit_ci::LintResult> {
    let project = project.clone();
    let pool = pool.clone();
    storage::run(move || {
        let root = storage::root(project.id)?;
        let reader = bigit_git::read::Reader::open(&root).map_err(|_| ERROR)?;
        let (source, file_name) = match content {
            Some(c) => (c, project.ci_config_path.clone()),
            None => {
                let mut found = None;
                for path in [project.ci_config_path.as_str(), ".gitlab-ci.yml"] {
                    if let Ok(text) = read_file(&reader, &sha, path) {
                        found = Some((text, path.to_owned()));
                        break;
                    }
                }
                found.ok_or(HIDDEN)?
            }
        };
        let includes = Includes {
            reader: &reader,
            sha: sha.clone(),
            own_path: project.full_path.clone(),
            default_branch: project.default_branch.clone(),
            pool,
            user,
            handle: tokio::runtime::Handle::current(),
        };
        let opts = ParseOptions {
            config_file: file_name,
            allow_agent_executor: false,
        };
        Ok(bigit_ci::lint(&source, &includes, &opts))
    })
    .await
}

//! Pipelines, jobs, traces and artifacts for the UI and API; merge request pipelines and
//! "merge when pipeline succeeds".
//!
//! Roles (GitLab): read with Reporter (any signed-in user on an internal project); run,
//! retry, cancel and play with Developer plus access to the protected ref; erase with
//! Maintainer; delete with Owner. Hidden projects and resources answer 404.
use super::*;
use crate::ci::process::{Action, act};
use crate::namespaces::Bucket;
use axum::{
    Json,
    extract::{Path, Query},
    response::{IntoResponse, Response},
};
use bigit_ci::{Variable, predefined::PipelineSource};
use bigit_db::ci::files;
use bigit_storage::{ArtifactFile as StoredFile, StorageKey};
use serde::Deserialize;

pub(crate) fn register(mut app: axum::Router) -> axum::Router {
    app = api::pipelines(app, list);
    app = api::create_pipeline(app, create);
    app = api::pipeline(app, get);
    app = api::delete_pipeline(app, remove);
    app = api::retry_pipeline(app, retry_pipeline);
    app = api::cancel_pipeline(app, cancel_pipeline);
    app = api::pipeline_jobs(app, jobs);
    app = api::project_jobs(app, project_jobs);
    app = api::project_artifacts(app, project_artifacts);
    app = api::job(app, job);
    app = api::retry_job(app, retry_job);
    app = api::cancel_job(app, cancel_job);
    app = api::play_job(app, play_job);
    app = api::erase_job(app, erase_job);
    app = api::job_trace(app, trace);
    app = api::job_artifacts(app, artifacts);
    app = api::job_artifacts_tree(app, artifacts_tree);
    app = api::job_artifact_file(app, artifact_file);
    app = api::ref_artifact_file(app, ref_artifact_file);
    app = api::keep_job_artifacts(app, keep_artifacts);
    app = api::delete_job_artifacts(app, delete_artifacts);
    app = super::reports::register(app);
    app = api::merge_request_pipelines(app, mr_pipelines);
    app = api::merge_when_pipeline_succeeds(app, set_auto_merge);
    api::cancel_merge_when_pipeline_succeeds(app, unset_auto_merge)
}

const MAX_VARIABLES: usize = 50;
const MAX_TRACE_SLICE: i64 = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListQuery {
    status: Option<String>,
    #[serde(rename = "ref")]
    ref_name: Option<String>,
    sha: Option<String>,
    source: Option<String>,
    username: Option<String>,
    before: Option<i64>,
    per_page: Option<i64>,
}

async fn list(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<api::Pipeline>>> {
    let ctx = project(&a, &id, REPORTER).await?;
    if q.status
        .as_deref()
        .is_some_and(|s| bigit_ci::Status::parse(s).is_none())
        || q.sha.as_deref().is_some_and(|s| !bigit_core::refs::oid(s))
        || q.username
            .as_deref()
            .is_some_and(|u| u.is_empty() || u.len() > 255)
    {
        return Err(BAD);
    }
    let rows = db::pipelines(
        &a.pool,
        ctx.project.id,
        &db::PipelineFilter {
            status: q.status.as_deref(),
            ref_name: q.ref_name.as_deref(),
            sha: q.sha.as_deref(),
            source: q.source.as_deref(),
            mr_id: None,
            username: q.username.as_deref(),
            before: q.before.unwrap_or(i64::MAX),
            limit: per_page(q.per_page)?,
        },
    )
    .await
    .map_err(internal)?;
    let ids: Vec<i64> = rows.iter().map(|p| p.id).collect();
    let mut stages: std::collections::HashMap<i64, Vec<api::Stage>> = Default::default();
    for (pipeline, s) in db::stages_of(&a.pool, &ids).await.map_err(internal)? {
        stages.entry(pipeline).or_default().push(api::Stage {
            name: s.name,
            position: s.position,
            status: s.status,
            warnings: s.warnings,
        });
    }
    Ok(Json(
        rows.into_iter()
            .map(|p| {
                let own = stages.remove(&p.id).unwrap_or_default();
                pipeline_view(p, Some(own))
            })
            .collect(),
    ))
}

async fn view(pool: &PgPool, project: i64, id: i64) -> Result<api::Pipeline> {
    let p = db::pipeline(pool, project, id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let stages = db::stages(pool, id)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|s| api::Stage {
            name: s.name,
            position: s.position,
            status: s.status,
            warnings: s.warnings,
        })
        .collect();
    Ok(pipeline_view(p, Some(stages)))
}

async fn get(a: Authorized, Path((id, pid)): Path<(String, i64)>) -> Result<Json<api::Pipeline>> {
    let ctx = project(&a, &id, REPORTER).await?;
    view(&a.pool, ctx.project.id, pid).await.map(Json)
}

/// Validates run-time variables (web, API, trigger, schedule).
pub(crate) fn run_variables(input: &[api::PipelineVariableInput]) -> Result<Vec<Variable>> {
    if input.len() > MAX_VARIABLES {
        return Err(BAD);
    }
    input
        .iter()
        .map(|v| {
            bigit_ci::vars::validate_key(&v.key).map_err(|_| BAD)?;
            if v.value.len() > 10_000 {
                return Err(BAD);
            }
            let file = match v.variable_type.as_deref() {
                None | Some("env_var") => false,
                Some("file") => true,
                Some(_) => return Err(BAD),
            };
            let mut var = Variable::new(v.key.clone(), v.value.clone());
            var.file = file;
            Ok(var)
        })
        .collect()
}

/// Resolves a branch or tag name to `(sha, tag)`.
pub(crate) async fn resolve_ref(project: i64, name: &str) -> Result<(String, bool)> {
    if !bigit_core::refs::valid(name, false) {
        return Err(BAD);
    }
    let root = crate::refs::storage::root(project)?;
    let name = name.to_owned();
    crate::refs::storage::run(move || {
        let reader = bigit_git::read::Reader::open(&root).map_err(|_| ERROR)?;
        let out = bigit_git::repo::command(&root)
            .args([
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{name}"),
            ])
            .status()
            .map_err(|_| ERROR)?;
        let tag = !out.success();
        let id = reader.resolve(&name).map_err(|_| BAD)?;
        Ok((id.to_string(), tag))
    })
    .await
}

/// Starts a pipeline for a user-chosen ref (web, API, trigger, schedule play).
pub(crate) async fn run_pipeline(
    pool: &PgPool,
    ctx: &Ctx,
    user: i64,
    ref_name: &str,
    source: PipelineSource,
    variables: Vec<Variable>,
    schedule: Option<i64>,
) -> Result<api::Pipeline> {
    let (sha, tag) = resolve_ref(ctx.project.id, ref_name).await?;
    let access = ref_access(pool, ctx.project.id, ref_name, tag, ctx.level).await?;
    if !access.allowed {
        return Err(DENIED);
    }
    let outcome = super::create::create(
        pool,
        super::create::Trigger {
            project: ctx.project.id,
            ref_name: ref_name.to_owned(),
            tag,
            sha,
            before_sha: None,
            source,
            user,
            mr: None,
            schedule,
            variables,
            skip: false,
            hold_deploy: false,
        },
    )
    .await?;
    match outcome {
        super::create::Outcome::Created(id) => view(pool, ctx.project.id, id).await,
        super::create::Outcome::Skipped(_) => Err(BAD),
    }
}

async fn create(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::CreatePipeline>,
) -> Result<Response> {
    let ctx = project(&a, &id, DEVELOPER).await?;
    a.limit(Bucket::MergeRequest).await?;
    let vars = run_variables(&input.variables)?;
    let p = run_pipeline(
        &a.pool,
        &ctx,
        a.viewer,
        &input.ref_name,
        PipelineSource::Web,
        vars,
        None,
    )
    .await?;
    Ok((Status::CREATED, Json(p)).into_response())
}

async fn remove(a: Authorized, Path((id, pid)): Path<(String, i64)>) -> Result<Status> {
    let ctx = project(&a, &id, OWNER).await?;
    db::pipeline(&a.pool, ctx.project.id, pid)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if db::delete_pipeline(&a.pool, ctx.project.id, pid, a.viewer)
        .await
        .map_err(internal)?
    {
        Ok(Status::NO_CONTENT)
    } else {
        Err(CONFLICT)
    }
}

/// The pipeline for an action, after checking the protected-ref permission.
async fn actionable(a: &Authorized, id: &str, pid: i64) -> Result<(Ctx, db::Pipeline)> {
    let ctx = project(a, id, DEVELOPER).await?;
    let p = db::pipeline(&a.pool, ctx.project.id, pid)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if !ref_access(&a.pool, ctx.project.id, &p.ref_name, p.tag, ctx.level)
        .await?
        .allowed
    {
        return Err(DENIED);
    }
    Ok((ctx, p))
}

async fn retry_pipeline(
    a: Authorized,
    Path((id, pid)): Path<(String, i64)>,
) -> Result<Json<api::Pipeline>> {
    let (ctx, _) = actionable(&a, &id, pid).await?;
    act(&a.pool, pid, a.viewer, Action::RetryPipeline).await?;
    view(&a.pool, ctx.project.id, pid).await.map(Json)
}

async fn cancel_pipeline(
    a: Authorized,
    Path((id, pid)): Path<(String, i64)>,
) -> Result<Json<api::Pipeline>> {
    let (ctx, _) = actionable(&a, &id, pid).await?;
    act(&a.pool, pid, a.viewer, Action::CancelPipeline).await?;
    view(&a.pool, ctx.project.id, pid).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobsQuery {
    include_retried: Option<bool>,
}

async fn jobs(
    a: Authorized,
    Path((id, pid)): Path<(String, i64)>,
    Query(q): Query<JobsQuery>,
) -> Result<Json<Vec<api::Job>>> {
    let ctx = project(&a, &id, REPORTER).await?;
    db::pipeline(&a.pool, ctx.project.id, pid)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let rows = db::jobs(
        &a.pool,
        ctx.project.id,
        pid,
        q.include_retried.unwrap_or(false),
    )
    .await
    .map_err(internal)?;
    Ok(Json(rows.into_iter().map(job_view).collect()))
}

/// `scope[]` (repeatable job statuses), `before` (keyset) and `per_page` of the project
/// jobs and artifacts lists. Unknown keys are refused like everywhere else.
struct ProjectJobsQuery {
    scope: Vec<String>,
    before: Option<i64>,
    per_page: Option<i64>,
}

fn project_jobs_query(raw: Option<&str>, scoped: bool) -> Result<ProjectJobsQuery> {
    let mut q = ProjectJobsQuery {
        scope: Vec::new(),
        before: None,
        per_page: None,
    };
    for pair in raw.unwrap_or("").split('&').filter(|p| !p.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match key {
            "scope[]" | "scope%5B%5D" | "scope%5b%5d" | "scope" if scoped => {
                if bigit_ci::Status::parse(value).is_none() || q.scope.len() >= 16 {
                    return Err(BAD);
                }
                q.scope.push(value.to_owned());
            }
            "before" if q.before.is_none() => q.before = Some(value.parse().map_err(|_| BAD)?),
            "per_page" if q.per_page.is_none() => {
                q.per_page = Some(value.parse().map_err(|_| BAD)?)
            }
            _ => return Err(BAD),
        }
    }
    Ok(q)
}

async fn list_project_jobs(
    a: Authorized,
    id: String,
    raw: Option<String>,
    artifacts_only: bool,
) -> Result<Response> {
    let q = project_jobs_query(raw.as_deref(), !artifacts_only)?;
    let ctx = project(&a, &id, REPORTER).await?;
    let limit = per_page(q.per_page)?;
    let mut rows = db::project_jobs(
        &a.pool,
        ctx.project.id,
        &q.scope,
        artifacts_only,
        q.before.unwrap_or(i64::MAX),
        limit + 1,
    )
    .await
    .map_err(internal)?;
    let mut headers = axum::http::HeaderMap::new();
    if rows.len() as i64 > limit {
        rows.truncate(limit as usize);
        if let Some(last) = rows.last() {
            headers.insert("x-next-cursor", last.id.into());
        }
    }
    Ok((
        headers,
        Json(rows.into_iter().map(job_view).collect::<Vec<_>>()),
    )
        .into_response())
}

/// `GET /projects/{id}/jobs?scope[]=failed&scope[]=success`: the project's jobs, newest
/// first; `X-Next-Cursor` is the `before` value of the next page.
async fn project_jobs(
    a: Authorized,
    Path(id): Path<String>,
    axum::extract::RawQuery(raw): axum::extract::RawQuery,
) -> Result<Response> {
    list_project_jobs(a, id, raw, false).await
}

/// `GET /projects/{id}/artifacts`: jobs whose artifact archive still exists.
async fn project_artifacts(
    a: Authorized,
    Path(id): Path<String>,
    axum::extract::RawQuery(raw): axum::extract::RawQuery,
) -> Result<Response> {
    list_project_jobs(a, id, raw, true).await
}

async fn load_job(a: &Authorized, ctx: &Ctx, job: i64) -> Result<db::Job> {
    db::job(&a.pool, ctx.project.id, job)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)
}

async fn job(a: Authorized, Path((id, jid)): Path<(String, i64)>) -> Result<Json<api::Job>> {
    let ctx = project(&a, &id, REPORTER).await?;
    load_job(&a, &ctx, jid).await.map(job_view).map(Json)
}

async fn job_action(
    a: Authorized,
    id: String,
    jid: i64,
    action: fn(i64) -> Action,
) -> Result<api::Job> {
    let ctx = project(&a, &id, DEVELOPER).await?;
    let j = load_job(&a, &ctx, jid).await?;
    if !ref_access(
        &a.pool,
        ctx.project.id,
        &j.ref_name,
        ref_is_tag(&a.pool, j.pipeline_id, ctx.project.id).await?,
        ctx.level,
    )
    .await?
    .allowed
    {
        return Err(DENIED);
    }
    if j.retried {
        return Err(CONFLICT);
    }
    let produced = act(&a.pool, j.pipeline_id, a.viewer, action(jid))
        .await?
        .unwrap_or(jid);
    load_job(&a, &ctx, produced).await.map(job_view)
}

async fn ref_is_tag(pool: &PgPool, pipeline: i64, project: i64) -> Result<bool> {
    Ok(db::pipeline(pool, project, pipeline)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?
        .tag)
}

async fn retry_job(a: Authorized, Path((id, jid)): Path<(String, i64)>) -> Result<Response> {
    let job = job_action(a, id, jid, Action::RetryJob).await?;
    Ok((Status::CREATED, Json(job)).into_response())
}

async fn cancel_job(a: Authorized, Path((id, jid)): Path<(String, i64)>) -> Result<Json<api::Job>> {
    job_action(a, id, jid, Action::CancelJob).await.map(Json)
}

async fn play_job(
    a: Authorized,
    Path((id, jid)): Path<(String, i64)>,
    body: axum::body::Bytes,
) -> Result<Json<api::Job>> {
    // GitLab's `job_variables_attributes` is not supported: refuse any body that asks for
    // something rather than silently running the job without the caller's variables.
    if !play_body_is_empty(&body) {
        return Err(BAD);
    }
    job_action(a, id, jid, Action::PlayJob).await.map(Json)
}

/// An absent body, whitespace, `{}` or `null`.
fn play_body_is_empty(body: &[u8]) -> bool {
    if body.iter().all(u8::is_ascii_whitespace) {
        return true;
    }
    match serde_json::from_slice::<serde_json::Value>(body) {
        Ok(serde_json::Value::Null) => true,
        Ok(serde_json::Value::Object(map)) => map.is_empty(),
        _ => false,
    }
}

#[cfg(test)]
mod play_body {
    #[test]
    fn only_empty_bodies() {
        for ok in [&b""[..], b"  ", b"{}", b"null", b" { } "] {
            assert!(super::play_body_is_empty(ok));
        }
        for bad in [
            &br#"{"job_variables_attributes":[{"key":"A","value":"1"}]}"#[..],
            b"[]",
            b"x",
        ] {
            assert!(!super::play_body_is_empty(bad));
        }
    }
}

async fn erase_job(a: Authorized, Path((id, jid)): Path<(String, i64)>) -> Result<Json<api::Job>> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    load_job(&a, &ctx, jid).await?;
    if !db::erase(&a.pool, ctx.project.id, jid, a.viewer)
        .await
        .map_err(internal)?
    {
        return Err(CONFLICT);
    }
    if let Ok(key) = StorageKey::artifact(ctx.project.id, jid, StoredFile::Archive)
        && let Ok(storage) = crate::uploads::storage().await
    {
        let _ = bigit_storage::Storage::delete(storage, &key).await;
    }
    load_job(&a, &ctx, jid).await.map(job_view).map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TraceQuery {
    offset: Option<i64>,
    limit: Option<i64>,
}

/// The longest prefix of `data` made of whole UTF-8 characters, unless the slice ends the
/// log (a truncated character then is replaced).
fn whole_chars(data: &[u8], at_end: bool) -> usize {
    if at_end {
        return data.len();
    }
    match std::str::from_utf8(data) {
        Ok(_) => data.len(),
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        Err(_) => data.len(),
    }
}

async fn trace(
    a: Authorized,
    Path((id, jid)): Path<(String, i64)>,
    Query(q): Query<TraceQuery>,
) -> Result<Json<api::JobTrace>> {
    let ctx = project(&a, &id, REPORTER).await?;
    let j = load_job(&a, &ctx, jid).await?;
    let offset = q.offset.unwrap_or(0);
    let limit = q.limit.unwrap_or(MAX_TRACE_SLICE);
    if offset < 0 || !(1..=MAX_TRACE_SLICE).contains(&limit) {
        return Err(BAD);
    }
    let stored = j.trace_size.min(super::runner::TRACE_CAP);
    let data = files::trace(&a.pool, jid, offset, limit)
        .await
        .map_err(internal)?;
    let complete = bigit_ci::Status::parse(&j.status).is_some_and(bigit_ci::Status::is_completed);
    let take = whole_chars(&data, offset + data.len() as i64 >= stored);
    let content = String::from_utf8_lossy(&data[..take]).into_owned();
    Ok(Json(api::JobTrace {
        content,
        offset,
        next_offset: offset + take as i64,
        size: j.trace_size,
        complete,
        truncated: j.trace_size > super::runner::TRACE_CAP,
    }))
}

async fn artifacts(a: Authorized, Path((id, jid)): Path<(String, i64)>) -> Result<Response> {
    let ctx = project(&a, &id, REPORTER).await?;
    load_job(&a, &ctx, jid).await?;
    files::artifact(&a.pool, jid, "archive")
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let key = StorageKey::artifact(ctx.project.id, jid, StoredFile::Archive).map_err(|_| ERROR)?;
    super::runner::send_file(&key, "application/zip", &format!("artifacts-{jid}.zip")).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TreeQuery {
    path: Option<String>,
}

async fn artifacts_tree(
    a: Authorized,
    Path((id, jid)): Path<(String, i64)>,
    Query(q): Query<TreeQuery>,
) -> Result<Json<api::ArtifactTree>> {
    let ctx = project(&a, &id, REPORTER).await?;
    load_job(&a, &ctx, jid).await?;
    files::artifact(&a.pool, jid, "archive")
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let path = q.path.unwrap_or_default();
    let path = path.trim_matches('/');
    if !path.is_empty() && !super::zip::safe_name(path) {
        return Err(BAD);
    }
    let key = StorageKey::artifact(ctx.project.id, jid, StoredFile::Archive).map_err(|_| ERROR)?;
    let storage = crate::uploads::storage().await?;
    let listing = super::zip::read(storage, &key).await.map_err(|s| {
        if s == BAD {
            Status::UNPROCESSABLE_ENTITY
        } else {
            s
        }
    })?;
    let entries = super::zip::children(&listing, path)
        .into_iter()
        .map(|e| api::ArtifactEntry {
            name: e.name.rsplit('/').next().unwrap_or(&e.name).to_owned(),
            path: e.name,
            kind: if e.dir { "directory" } else { "file" }.into(),
            size: e.size,
        })
        .collect();
    Ok(Json(api::ArtifactTree {
        path: path.to_owned(),
        entries,
        truncated: listing.truncated,
    }))
}

/// A file path inside an archive, as requested.
fn entry_path(raw: &str) -> Result<&str> {
    let path = raw.trim_start_matches('/');
    if path.is_empty() || path.ends_with('/') || !super::zip::safe_name(path) {
        return Err(BAD);
    }
    Ok(path)
}

/// Streams one file of a job's archive with the upload serving headers: attachment unless
/// the content sniffs as a safe raster image, `nosniff`, a sandboxing CSP.
async fn send_entry(project: i64, job: i64, path: &str) -> Result<Response> {
    use tokio::io::AsyncReadExt;
    let key = StorageKey::artifact(project, job, StoredFile::Archive).map_err(|_| ERROR)?;
    let storage = crate::uploads::storage().await?;
    let unreadable = |s: Status| {
        if s == BAD {
            Status::UNPROCESSABLE_ENTITY
        } else {
            s
        }
    };
    let entry = super::zip::open_entry(storage, &key, path)
        .await
        .map_err(unreadable)?;
    let mut reader = entry.reader;
    let mut head = vec![0u8; bigit_storage::upload::SNIFF_LEN];
    let mut filled = 0;
    while filled < head.len() {
        let n = reader
            .read(&mut head[filled..])
            .await
            .map_err(|_| Status::UNPROCESSABLE_ENTITY)?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    head.truncate(filled);
    let kind = bigit_storage::upload::sniff(&head);
    let name = path.rsplit('/').next().unwrap_or(path);
    let body = std::io::Cursor::new(head).chain(reader);
    let mut resp =
        axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(body)).into_response();
    let h = resp.headers_mut();
    for (k, v) in bigit_storage::upload::serve_headers(kind, name) {
        h.insert(
            axum::http::HeaderName::from_static(k),
            axum::http::HeaderValue::from_str(&v).map_err(|_| ERROR)?,
        );
    }
    h.insert(
        axum::http::header::CONTENT_LENGTH,
        axum::http::HeaderValue::from(entry.size),
    );
    h.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("private, no-store"),
    );
    Ok(resp)
}

async fn artifact_file(
    a: Authorized,
    Path((id, jid, path)): Path<(String, i64, String)>,
) -> Result<Response> {
    let ctx = project(&a, &id, REPORTER).await?;
    load_job(&a, &ctx, jid).await?;
    let path = entry_path(&path)?;
    files::artifact(&a.pool, jid, "archive")
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    send_entry(ctx.project.id, jid, path).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefArtifactQuery {
    job: String,
}

async fn ref_artifact_file(
    a: Authorized,
    Path((id, ref_name, path)): Path<(String, String, String)>,
    Query(q): Query<RefArtifactQuery>,
) -> Result<Response> {
    let ctx = project(&a, &id, REPORTER).await?;
    let path = entry_path(&path)?;
    if ref_name.is_empty() || ref_name.len() > 255 || q.job.is_empty() || q.job.len() > 255 {
        return Err(BAD);
    }
    let jid = files::latest_ref_job(&a.pool, ctx.project.id, &ref_name, &q.job)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    send_entry(ctx.project.id, jid, path).await
}

async fn keep_artifacts(
    a: Authorized,
    Path((id, jid)): Path<(String, i64)>,
) -> Result<Json<api::Job>> {
    let ctx = project(&a, &id, DEVELOPER).await?;
    load_job(&a, &ctx, jid).await?;
    if !files::keep_artifacts(&a.pool, ctx.project.id, jid, a.viewer)
        .await
        .map_err(internal)?
    {
        return Err(HIDDEN);
    }
    load_job(&a, &ctx, jid).await.map(job_view).map(Json)
}

async fn delete_artifacts(a: Authorized, Path((id, jid)): Path<(String, i64)>) -> Result<Status> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    load_job(&a, &ctx, jid).await?;
    if !files::delete_artifacts(&a.pool, ctx.project.id, jid, a.viewer)
        .await
        .map_err(internal)?
    {
        return Err(HIDDEN);
    }
    if let Ok(key) = StorageKey::artifact(ctx.project.id, jid, StoredFile::Archive)
        && let Ok(storage) = crate::uploads::storage().await
    {
        let _ = bigit_storage::Storage::delete(storage, &key).await;
    }
    Ok(Status::NO_CONTENT)
}

// ---------------------------------------------------------------------------------------
// Merge requests.

async fn mr_pipelines(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
) -> Result<Json<Vec<api::Pipeline>>> {
    let p = crate::merge_requests::project(&a, &id, false).await?;
    let m = crate::merge_requests::readable(&a, &p, iid).await?;
    let ctx = project(&a, &id, REPORTER).await?;
    let mut rows = db::pipelines(
        &a.pool,
        ctx.project.id,
        &db::PipelineFilter {
            status: None,
            ref_name: None,
            sha: None,
            source: None,
            mr_id: Some(m.id),
            username: None,
            before: i64::MAX,
            limit: 100,
        },
    )
    .await
    .map_err(internal)?;
    let branch = db::pipelines(
        &a.pool,
        ctx.project.id,
        &db::PipelineFilter {
            status: None,
            ref_name: Some(&m.source_branch),
            sha: Some(&m.head_sha),
            source: None,
            mr_id: None,
            username: None,
            before: i64::MAX,
            limit: 100,
        },
    )
    .await
    .map_err(internal)?;
    for b in branch {
        if !rows.iter().any(|r| r.id == b.id) {
            rows.push(b);
        }
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.id));
    Ok(Json(
        rows.into_iter().map(|p| pipeline_view(p, None)).collect(),
    ))
}

async fn set_auto_merge(a: Authorized, Path((id, iid)): Path<(String, i64)>) -> Result<Status> {
    let p = crate::merge_requests::project(&a, &id, true).await?;
    let m = crate::merge_requests::readable(&a, &p, iid).await?;
    let (can_merge, mergeable) =
        crate::merge_requests::merge::mergeable_except_pipeline(&a, &p, &m).await?;
    if !can_merge {
        return Err(DENIED);
    }
    if m.state != "opened" {
        return Err(CONFLICT);
    }
    if !mergeable {
        return Err(Status::UNPROCESSABLE_ENTITY);
    }
    let active = db::latest_for_sha(&a.pool, p.id, &m.head_sha, &m.source_branch, m.id)
        .await
        .map_err(internal)?
        .is_some_and(|(_, s)| bigit_ci::Status::parse(&s).is_some_and(|s| !s.is_completed()));
    if !active {
        return Err(CONFLICT);
    }
    let mut tx = a.pool.begin().await.map_err(internal)?;
    if !db::set_auto_merge(&mut tx, m.id, a.viewer, &m.head_sha)
        .await
        .map_err(internal)?
    {
        return Err(CONFLICT);
    }
    bigit_db::notes::system(
        &mut tx,
        &bigit_db::notes::Noteable {
            project_id: p.id,
            kind: "mr",
            id: m.id,
        },
        a.viewer,
        "merge_when_pipeline_succeeds",
        "enabled an automatic merge when the pipeline succeeds",
    )
    .await
    .map_err(internal)?;
    db::audit(
        &mut tx,
        a.viewer,
        "merge_request.auto_merge_set",
        "project",
        p.id,
        serde_json::json!({"merge_request_id": m.id}),
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

async fn unset_auto_merge(a: Authorized, Path((id, iid)): Path<(String, i64)>) -> Result<Status> {
    let p = crate::merge_requests::project(&a, &id, true).await?;
    let m = crate::merge_requests::readable(&a, &p, iid).await?;
    let (can_merge, _) =
        crate::merge_requests::merge::mergeable_except_pipeline(&a, &p, &m).await?;
    if !can_merge {
        return Err(DENIED);
    }
    super::process::cancel_auto_merge(&a.pool, m.id, a.viewer, "user").await;
    Ok(Status::NO_CONTENT)
}

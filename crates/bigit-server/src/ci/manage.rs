//! Runners, registration tokens, CI variables, project CI settings and CI lint.
//!
//! Roles (GitLab): project runners and variables need Maintainer; group runners need
//! Owner and group variables Maintainer; instance runners and variables need an
//! administrator in sudo mode. Variable values are sealed (`MasterKey::seal_column`) and
//! never written to the audit log. Only `reveal_variable` returns one: a project or group
//! variable, to a Maintainer who types their password in the same request.
use super::*;
use crate::identity::{AdminSudo, Authorized as Identity, Session};
use crate::namespaces::Bucket;
use axum::{
    Json,
    extract::{Path, Query},
    response::{IntoResponse, Response},
};
use bigit_crypto::digest;
use bigit_db::{
    PgConnection,
    ci::{runners as rdb, settings as vdb},
    identity::Limit,
};
use bigit_server::contract::Reauthenticate;
use secrecy::ExposeSecret;
use serde::Deserialize;

pub(crate) fn register(mut app: axum::Router) -> axum::Router {
    app = api::project_runners(app, project_runners);
    app = api::group_runners(app, group_runners);
    app = api::instance_runners(app, instance_runners);
    app = api::update_runner(app, update_runner);
    app = api::delete_runner(app, delete_runner);
    app = api::reset_project_registration_token(app, reset_project_token);
    app = api::reset_group_registration_token(app, reset_group_token);
    app = api::reset_instance_registration_token(app, reset_instance_token);
    app = api::project_variables(app, project_variables);
    app = api::inherited_variables(app, inherited_variables);
    app = api::create_project_variable(app, create_project_variable);
    app = api::update_project_variable(app, update_project_variable);
    app = api::delete_project_variable(app, delete_project_variable);
    app = api::reveal_project_variable(app, reveal_project_variable);
    app = api::group_variables(app, group_variables);
    app = api::create_group_variable(app, create_group_variable);
    app = api::update_group_variable(app, update_group_variable);
    app = api::delete_group_variable(app, delete_group_variable);
    app = api::reveal_group_variable(app, reveal_group_variable);
    app = api::instance_variables(app, instance_variables);
    app = api::create_instance_variable(app, create_instance_variable);
    app = api::update_instance_variable(app, update_instance_variable);
    app = api::delete_instance_variable(app, delete_instance_variable);
    app = api::ci_settings(app, settings);
    app = api::update_ci_settings(app, update_settings);
    api::ci_lint(app, lint)
}

/// A group the viewer administers at `minimum`; 404 when the group is hidden, 403 when it
/// is visible but the role is too low.
pub(crate) async fn group(
    a: &Authorized,
    id: &str,
    minimum: i16,
) -> Result<bigit_db::namespaces::Group> {
    let key = crate::namespaces::lookup(id)?;
    let g = bigit_db::namespaces::group(&a.pool, a.viewer, key)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if g.level >= minimum {
        return Ok(g);
    }
    if crate::namespaces::readable(&a.pool, a.viewer, "group", g.id)
        .await
        .is_ok()
    {
        Err(DENIED)
    } else {
        Err(HIDDEN)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    after: Option<i64>,
    per_page: Option<i64>,
}

fn runner_view(r: rdb::RunnerView) -> api::Runner {
    api::Runner {
        id: r.id,
        runner_type: format!("{}_type", r.runner_type),
        description: r.description,
        token_prefix: r.token_prefix,
        tag_list: r.tags,
        run_untagged: r.run_untagged,
        locked: r.locked,
        paused: r.paused,
        access_level: if r.protected_only {
            "ref_protected"
        } else {
            "not_protected"
        }
        .into(),
        executors: r.executors,
        max_concurrent: r.max_concurrent,
        maximum_timeout: r.maximum_timeout_s,
        version: r.version,
        platform: r.platform,
        architecture: r.architecture,
        ip_address: r.ip_address,
        contacted_at: r.contacted_at,
        created_at: r.created_at,
        online: r.online,
        running_jobs: r.running_jobs,
    }
}

async fn list(
    pool: &PgPool,
    scope: &str,
    id: Option<i64>,
    ns: Option<i64>,
    q: &Page,
) -> Result<Json<Vec<api::Runner>>> {
    let rows = rdb::list(
        pool,
        scope,
        id,
        ns,
        q.after.unwrap_or(0),
        per_page(q.per_page)?,
    )
    .await
    .map_err(internal)?;
    Ok(Json(rows.into_iter().map(runner_view).collect()))
}

async fn project_runners(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<Page>,
) -> Result<Json<Vec<api::Runner>>> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    list(
        &a.pool,
        "project",
        Some(ctx.project.id),
        Some(ctx.project.namespace_id),
        &q,
    )
    .await
}

async fn group_runners(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<Page>,
) -> Result<Json<Vec<api::Runner>>> {
    let g = group(&a, &id, OWNER).await?;
    list(&a.pool, "group", Some(g.id), None, &q).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AllQuery {
    after: Option<i64>,
    per_page: Option<i64>,
    #[serde(rename = "type")]
    runner_type: Option<String>,
    status: Option<String>,
    paused: Option<bool>,
    tag_list: Option<String>,
}

/// `GET /runners/all`: every runner (instance, group and project), for administrators in
/// sudo mode, filtered like GitLab (`type`, `status`, `paused`, `tag_list`).
async fn instance_runners(a: Identity<AdminSudo>, Query(q): Query<AllQuery>) -> Result<Response> {
    a.principal()?;
    let runner_type = match q.runner_type.as_deref() {
        None => None,
        Some("instance_type") => Some("instance"),
        Some("group_type") => Some("group"),
        Some("project_type") => Some("project"),
        Some(_) => return Err(BAD),
    };
    if q.status
        .as_deref()
        .is_some_and(|s| !matches!(s, "online" | "offline" | "never_contacted"))
    {
        return Err(BAD);
    }
    let tags = q
        .tag_list
        .as_deref()
        .map(|list| {
            let split: Vec<String> = list.split(',').map(str::to_owned).collect();
            super::runner::valid_tags(&split)
        })
        .transpose()?
        .unwrap_or_default();
    let limit = per_page(q.per_page)?;
    let mut rows = rdb::all(
        &a.pool,
        &rdb::AllRunners {
            runner_type,
            status: q.status.as_deref(),
            paused: q.paused,
            tags: &tags,
            after: q.after.unwrap_or(0),
            limit: limit + 1,
        },
    )
    .await
    .map_err(internal)?;
    let mut headers = axum::http::HeaderMap::new();
    if rows.len() > limit as usize {
        rows.pop();
        headers.insert("x-next-cursor", rows[limit as usize - 1].id.into());
    }
    Ok((
        headers,
        Json(rows.into_iter().map(runner_view).collect::<Vec<_>>()),
    )
        .into_response())
}

/// Who may change a runner: an administrator for instance runners, a group Owner for group
/// runners, a project Maintainer for project runners.
async fn manageable(a: &Authorized, id: i64) -> Result<()> {
    let (kind, group_id, project_id) = rdb::owner(&a.pool, id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    match (kind.as_str(), group_id, project_id) {
        ("group", Some(g), _) => group(a, &g.to_string(), OWNER).await.map(|_| ()),
        ("project", _, Some(p)) => project(a, &p.to_string(), MAINTAINER).await.map(|_| ()),
        ("instance", _, _) if rdb::is_admin(&a.pool, a.viewer).await.map_err(internal)? => Ok(()),
        _ => Err(HIDDEN),
    }
}

async fn update_runner(
    a: Authorized,
    Path(id): Path<i64>,
    Json(input): Json<api::UpdateRunner>,
) -> Result<Json<api::Runner>> {
    manageable(&a, id).await?;
    let tags = input
        .tag_list
        .as_deref()
        .map(super::runner::valid_tags)
        .transpose()?;
    if input
        .description
        .as_deref()
        .is_some_and(|d| d.chars().count() > 255 || d.chars().any(char::is_control))
    {
        return Err(BAD);
    }
    let protected_only = match input.access_level.as_deref() {
        None => None,
        Some("ref_protected") => Some(true),
        Some("not_protected") => Some(false),
        Some(_) => return Err(BAD),
    };
    let timeout = match input.maximum_timeout {
        None => None,
        Some(0) => Some(None),
        Some(t) if (600..=2_592_000).contains(&t) => Some(Some(t)),
        Some(_) => return Err(BAD),
    };
    rdb::update(
        &a.pool,
        id,
        a.viewer,
        &rdb::RunnerUpdate {
            description: input.description.as_deref(),
            paused: input.paused,
            tags: tags.as_deref(),
            run_untagged: input.run_untagged,
            protected_only,
            maximum_timeout_s: timeout,
        },
    )
    .await
    .map_err(internal)?;
    let row = rdb::get(&a.pool, id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    Ok(Json(runner_view(row)))
}

async fn delete_runner(a: Authorized, Path(id): Path<i64>) -> Result<Status> {
    manageable(&a, id).await?;
    rdb::delete(&a.pool, id, a.viewer).await.map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

async fn rotate(pool: &PgPool, scope: &str, id: Option<i64>, actor: i64) -> Result<Response> {
    let secret = crate::tokens::issue_secret("bgrt_")?;
    let raw = secret.expose_secret();
    let expires_at = rdb::rotate_registration(
        pool,
        scope,
        id,
        &digest(raw),
        &raw[..8],
        actor,
        super::runner::REGISTRATION_TTL_DAYS,
    )
    .await
    .map_err(internal)?;
    Ok((
        Status::CREATED,
        Json(api::RegistrationToken {
            token: raw.to_owned(),
            expires_at,
        }),
    )
        .into_response())
}

async fn reset_project_token(a: Authorized, Path(id): Path<String>) -> Result<Response> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    rotate(&a.pool, "project", Some(ctx.project.id), a.viewer).await
}

async fn reset_group_token(a: Authorized, Path(id): Path<String>) -> Result<Response> {
    let g = group(&a, &id, OWNER).await?;
    rotate(&a.pool, "group", Some(g.id), a.viewer).await
}

async fn reset_instance_token(a: Identity<AdminSudo>) -> Result<Response> {
    let actor = a.principal()?.user_id;
    rotate(&a.pool, "instance", None, actor).await
}

// ---------------------------------------------------------------------------------------
// Variables.

fn variable_view(v: vdb::VariableRow) -> api::CiVariable {
    api::CiVariable {
        key: v.key,
        variable_type: v.var_type,
        protected: v.protected,
        masked: v.masked,
        raw: v.raw,
        environment_scope: v.environment_scope,
        description: v.description,
    }
}

const MAX_VALUE: usize = 10_000;

fn check_type(t: Option<&str>) -> Result<&'static str> {
    match t {
        None | Some("env_var") => Ok("env_var"),
        Some("file") => Ok("file"),
        Some(_) => Err(BAD),
    }
}

fn check_scope(scope_type: &str, env: Option<&str>) -> Result<String> {
    let env = env.unwrap_or("*");
    if env.is_empty()
        || env.len() > 255
        || env.chars().any(char::is_control)
        || (scope_type == "instance" && env != "*")
    {
        return Err(BAD);
    }
    Ok(env.to_owned())
}

fn check_description(d: Option<&str>) -> Result<()> {
    if d.is_some_and(|d| d.chars().count() > 255 || d.chars().any(char::is_control)) {
        Err(BAD)
    } else {
        Ok(())
    }
}

fn check_value(value: &str, masked: bool, raw: bool) -> Result<()> {
    if value.len() > MAX_VALUE || value.contains('\0') {
        return Err(BAD);
    }
    if masked {
        bigit_ci::vars::validate_masked_value(value, raw).map_err(|_| BAD)?;
    }
    Ok(())
}

async fn audit_variable(
    conn: &mut PgConnection,
    actor: i64,
    action: &str,
    scope_type: &str,
    scope_id: i64,
    key: &str,
) -> Result<()> {
    db::audit(
        conn,
        actor,
        action,
        scope_type,
        scope_id,
        serde_json::json!({"key": key}),
    )
    .await
    .map_err(internal)
}

async fn list_variables(
    pool: &PgPool,
    scope: &str,
    id: i64,
    after: Option<i64>,
) -> Result<Response> {
    let rows = vdb::variables(pool, scope, id, after.unwrap_or(0), PAGE)
        .await
        .map_err(internal)?;
    let next = next_page(rows.last().map(|v| v.id), rows.len());
    let body: Vec<_> = rows.into_iter().map(variable_view).collect();
    Ok((next, Json(body)).into_response())
}

/// Variables per page.
const PAGE: i64 = 100;

/// `X-Next-Cursor` after a full page.
fn next_page(last: Option<i64>, len: usize) -> Option<[(&'static str, String); 1]> {
    last.filter(|_| len as i64 == PAGE)
        .map(|id| [("x-next-cursor", id.to_string())])
}

async fn create_variable(
    pool: &PgPool,
    scope: &str,
    id: i64,
    actor: i64,
    v: api::CiVariableInput,
) -> Result<Response> {
    bigit_ci::vars::validate_key(&v.key).map_err(|_| BAD)?;
    let masked = v.masked.unwrap_or(false);
    let raw = v.raw.unwrap_or(false);
    check_value(&v.value, masked, raw)?;
    check_description(v.description.as_deref())?;
    let env = check_scope(scope, v.environment_scope.as_deref())?;
    let var_type = check_type(v.variable_type.as_deref())?;
    let key = crate::identity::master().await?;
    let mut tx = pool.begin().await.map_err(internal)?;
    let new = vdb::NewVariable {
        key: &v.key.clone(),
        description: v.description.as_deref(),
        masked,
        protected: v.protected.unwrap_or(false),
        raw,
        var_type,
        environment_scope: &env,
    };
    let row_id = vdb::insert_variable(&mut tx, scope, id, &new)
        .await
        .map_err(internal)?
        .ok_or(CONFLICT)?;
    let sealed = key
        .seal_column("ci_variables", "value_enc", row_id, v.value.as_bytes())
        .map_err(|_| ERROR)?;
    vdb::set_value(&mut tx, row_id, &sealed)
        .await
        .map_err(internal)?;
    audit_variable(&mut tx, actor, "ci_variable.create", scope, id, &v.key).await?;
    tx.commit().await.map_err(internal)?;
    let view = api::CiVariable {
        key: v.key,
        variable_type: var_type.into(),
        protected: new.protected,
        masked,
        raw,
        environment_scope: env,
        description: v.description,
    };
    Ok((Status::CREATED, Json(view)).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScopeQuery {
    environment_scope: Option<String>,
}

async fn update_variable(
    pool: &PgPool,
    scope: &str,
    id: i64,
    actor: i64,
    key_name: &str,
    env: Option<&str>,
    u: api::CiVariableUpdate,
) -> Result<Json<api::CiVariable>> {
    let env = check_scope(scope, env)?;
    let key = crate::identity::master().await?;
    let mut tx = pool.begin().await.map_err(internal)?;
    let row = vdb::variable_for_update(&mut tx, scope, id, key_name, &env)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let masked = u.masked.unwrap_or(row.masked);
    let raw = u.raw.unwrap_or(row.raw);
    match &u.value {
        Some(v) => check_value(v, masked, raw)?,
        None if masked && (!row.masked || raw != row.raw) => {
            let current = super::create::open_variable(key, &row)?;
            check_value(&current.value, masked, raw)?;
        }
        None => {}
    }
    check_description(u.description.as_deref())?;
    let new_env = match u.environment_scope.as_deref() {
        Some(e) => check_scope(scope, Some(e))?,
        None => row.environment_scope.clone(),
    };
    let var_type = match u.variable_type.as_deref() {
        Some(t) => check_type(Some(t))?,
        None => check_type(Some(&row.var_type))?,
    };
    let description = u.description.or(row.description.clone());
    let new = vdb::NewVariable {
        key: &row.key.clone(),
        description: description.as_deref(),
        masked,
        protected: u.protected.unwrap_or(row.protected),
        raw,
        var_type,
        environment_scope: &new_env,
    };
    if !vdb::update_flags(&mut tx, row.id, &new)
        .await
        .map_err(internal)?
    {
        return Err(CONFLICT);
    }
    if let Some(v) = &u.value {
        let sealed = key
            .seal_column("ci_variables", "value_enc", row.id, v.as_bytes())
            .map_err(|_| ERROR)?;
        vdb::set_value(&mut tx, row.id, &sealed)
            .await
            .map_err(internal)?;
    }
    audit_variable(&mut tx, actor, "ci_variable.update", scope, id, &row.key).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(api::CiVariable {
        key: row.key,
        variable_type: var_type.into(),
        protected: new.protected,
        masked,
        raw,
        environment_scope: new_env,
        description,
    }))
}

async fn delete_variable(
    pool: &PgPool,
    scope: &str,
    id: i64,
    actor: i64,
    key_name: &str,
    env: Option<&str>,
) -> Result<Status> {
    let env = check_scope(scope, env)?;
    let mut tx = pool.begin().await.map_err(internal)?;
    let row = vdb::variable_for_update(&mut tx, scope, id, key_name, &env)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    vdb::delete_variable(&mut tx, row.id)
        .await
        .map_err(internal)?;
    audit_variable(&mut tx, actor, "ci_variable.delete", scope, id, &row.key).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

/// Password attempts for revealing values, per person and address in 15 minutes. More than
/// sign-in allows, because every value takes one; the account's soft lock still ends
/// guessing after 20 wrong passwords.
const REVEALS: Limit = Limit {
    max: 60,
    window_seconds: 900,
};

/// Answers with a variable's value once the caller has proved their password in this very
/// request: sudo mode is neither needed nor enough. Every reveal is audited (without the
/// value). Tokens never get here (`Session`), so neither scripts nor MCP clients can read
/// a value.
async fn reveal_variable(
    who: &Identity<Session>,
    scope: &str,
    id: i64,
    key_name: &str,
    env: Option<&str>,
    proof: Reauthenticate,
) -> Result<Response> {
    let env = check_scope(scope, env)?;
    let actor = who.principal()?.user_id;
    if let Err(denied) = who
        .reauthenticate(proof.password, "variable-reveal", REVEALS)
        .await
    {
        return denied.answer();
    }
    let key = crate::identity::master().await?;
    let mut tx = who.pool.begin().await.map_err(internal)?;
    let row = vdb::variable_for_update(&mut tx, scope, id, key_name, &env)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let value = super::create::open_variable(key, &row)?.value;
    audit_variable(&mut tx, actor, "ci_variable.reveal", scope, id, &row.key).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(api::RevealedCiVariable { value }).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct After {
    after: Option<i64>,
}

async fn project_variables(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<After>,
) -> Result<Response> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    list_variables(&a.pool, "project", ctx.project.id, q.after).await
}
/// Names and flags of the group variables the project's jobs get, for the people who manage
/// its own variables. They may have no role in those groups, so nothing else is shown.
async fn inherited_variables(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<After>,
) -> Result<Response> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    let rows = vdb::inherited(
        &a.pool,
        a.viewer,
        ctx.project.id,
        q.after.unwrap_or(0),
        PAGE,
        a.group_ids(),
    )
    .await
    .map_err(internal)?;
    let next = next_page(rows.last().map(|v| v.id), rows.len());
    let body: Vec<_> = rows
        .into_iter()
        .map(|v| api::InheritedCiVariable {
            key: v.key,
            variable_type: v.var_type,
            protected: v.protected,
            masked: v.masked,
            raw: v.raw,
            environment_scope: v.environment_scope,
            description: v.description,
            group_path: v.group_path,
            can_reveal: v.manageable,
        })
        .collect();
    Ok((next, Json(body)).into_response())
}
async fn create_project_variable(
    a: Authorized,
    Path(id): Path<String>,
    Json(v): Json<api::CiVariableInput>,
) -> Result<Response> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    create_variable(&a.pool, "project", ctx.project.id, a.viewer, v).await
}
async fn update_project_variable(
    a: Authorized,
    Path((id, key)): Path<(String, String)>,
    Query(q): Query<ScopeQuery>,
    Json(u): Json<api::CiVariableUpdate>,
) -> Result<Json<api::CiVariable>> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    update_variable(
        &a.pool,
        "project",
        ctx.project.id,
        a.viewer,
        &key,
        q.environment_scope.as_deref(),
        u,
    )
    .await
}
async fn delete_project_variable(
    a: Authorized,
    Path((id, key)): Path<(String, String)>,
    Query(q): Query<ScopeQuery>,
) -> Result<Status> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    delete_variable(
        &a.pool,
        "project",
        ctx.project.id,
        a.viewer,
        &key,
        q.environment_scope.as_deref(),
    )
    .await
}
async fn reveal_project_variable(
    a: Authorized,
    who: Identity<Session>,
    Path((id, key)): Path<(String, String)>,
    Query(q): Query<ScopeQuery>,
    Json(proof): Json<Reauthenticate>,
) -> Result<Response> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    let env = q.environment_scope.as_deref();
    reveal_variable(&who, "project", ctx.project.id, &key, env, proof).await
}
async fn group_variables(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<After>,
) -> Result<Response> {
    let g = group(&a, &id, MAINTAINER).await?;
    list_variables(&a.pool, "group", g.id, q.after).await
}
async fn create_group_variable(
    a: Authorized,
    Path(id): Path<String>,
    Json(v): Json<api::CiVariableInput>,
) -> Result<Response> {
    let g = group(&a, &id, MAINTAINER).await?;
    create_variable(&a.pool, "group", g.id, a.viewer, v).await
}
async fn update_group_variable(
    a: Authorized,
    Path((id, key)): Path<(String, String)>,
    Query(q): Query<ScopeQuery>,
    Json(u): Json<api::CiVariableUpdate>,
) -> Result<Json<api::CiVariable>> {
    let g = group(&a, &id, MAINTAINER).await?;
    update_variable(
        &a.pool,
        "group",
        g.id,
        a.viewer,
        &key,
        q.environment_scope.as_deref(),
        u,
    )
    .await
}
async fn delete_group_variable(
    a: Authorized,
    Path((id, key)): Path<(String, String)>,
    Query(q): Query<ScopeQuery>,
) -> Result<Status> {
    let g = group(&a, &id, MAINTAINER).await?;
    delete_variable(
        &a.pool,
        "group",
        g.id,
        a.viewer,
        &key,
        q.environment_scope.as_deref(),
    )
    .await
}
async fn reveal_group_variable(
    a: Authorized,
    who: Identity<Session>,
    Path((id, key)): Path<(String, String)>,
    Query(q): Query<ScopeQuery>,
    Json(proof): Json<Reauthenticate>,
) -> Result<Response> {
    let g = group(&a, &id, MAINTAINER).await?;
    let env = q.environment_scope.as_deref();
    reveal_variable(&who, "group", g.id, &key, env, proof).await
}
async fn instance_variables(a: Identity<AdminSudo>, Query(q): Query<After>) -> Result<Response> {
    a.principal()?;
    list_variables(&a.pool, "instance", 0, q.after).await
}
async fn create_instance_variable(
    a: Identity<AdminSudo>,
    Json(v): Json<api::CiVariableInput>,
) -> Result<Response> {
    let actor = a.principal()?.user_id;
    create_variable(&a.pool, "instance", 0, actor, v).await
}
async fn update_instance_variable(
    a: Identity<AdminSudo>,
    Path(key): Path<String>,
    Json(u): Json<api::CiVariableUpdate>,
) -> Result<Json<api::CiVariable>> {
    let actor = a.principal()?.user_id;
    update_variable(&a.pool, "instance", 0, actor, &key, None, u).await
}
async fn delete_instance_variable(
    a: Identity<AdminSudo>,
    Path(key): Path<String>,
) -> Result<Status> {
    let actor = a.principal()?.user_id;
    delete_variable(&a.pool, "instance", 0, actor, &key, None).await
}

// ---------------------------------------------------------------------------------------
// Settings and lint.

fn settings_view(p: &db::ProjectCi) -> api::CiSettings {
    api::CiSettings {
        ci_config_path: p.ci_config_path.clone(),
        build_timeout: p.timeout_s,
        auto_cancel_pending_pipelines: p.auto_cancel,
    }
}

async fn settings(a: Authorized, Path(id): Path<String>) -> Result<Json<api::CiSettings>> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    Ok(Json(settings_view(&ctx.project)))
}

async fn update_settings(
    a: Authorized,
    Path(id): Path<String>,
    Json(u): Json<api::UpdateCiSettings>,
) -> Result<Json<api::CiSettings>> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    let path = u
        .ci_config_path
        .unwrap_or(ctx.project.ci_config_path.clone());
    if path.len() > 255 || !bigit_git::read::path_valid(&path) {
        return Err(BAD);
    }
    let timeout = u.build_timeout.unwrap_or(ctx.project.timeout_s);
    if !(600..=2_592_000).contains(&timeout) {
        return Err(BAD);
    }
    let auto = u
        .auto_cancel_pending_pipelines
        .unwrap_or(ctx.project.auto_cancel);
    db::update_settings(&a.pool, ctx.project.id, a.viewer, &path, timeout, auto)
        .await
        .map_err(internal)?;
    let p = db::project(&a.pool, ctx.project.id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    Ok(Json(settings_view(&p)))
}

fn message(d: bigit_ci::Diagnostic) -> api::LintMessage {
    api::LintMessage {
        message: d.message,
        path: d.path,
        file: d.location.as_ref().map(|l| l.file.clone()),
        line: d.location.as_ref().map(|l| l.line),
        column: d.location.as_ref().map(|l| l.column),
    }
}

async fn lint(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::LintInput>,
) -> Result<Json<api::LintResult>> {
    let ctx = project(&a, &id, DEVELOPER).await?;
    a.limit(Bucket::Edit).await?;
    if input
        .content
        .as_ref()
        .is_some_and(|c| c.len() > 1024 * 1024)
    {
        return Err(Status::PAYLOAD_TOO_LARGE);
    }
    let ref_name = input.ref_name.unwrap_or(ctx.project.default_branch.clone());
    let (sha, _) = super::api_handlers::resolve_ref(ctx.project.id, &ref_name)
        .await
        .map_err(|s| if s == BAD { HIDDEN } else { s })?;
    let result = super::create::lint(&a.pool, &ctx.project, a.viewer, sha, input.content).await?;
    Ok(Json(api::LintResult {
        valid: result.valid,
        errors: result.errors.into_iter().map(message).collect(),
        warnings: result.warnings.into_iter().map(message).collect(),
        merged_yaml: result.merged_yaml,
        includes: result
            .includes
            .into_iter()
            .map(|i| api::LintInclude {
                kind: i.kind,
                location: i.location,
                included_from: i.included_from,
            })
            .collect(),
        jobs: result
            .jobs
            .into_iter()
            .map(|j| api::LintJob {
                name: j.name,
                stage: j.stage,
                before_script: j.before_script,
                script: j.script,
                after_script: j.after_script,
                tag_list: j.tag_list,
                environment: j.environment,
                when: serde_json::to_value(j.when)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default(),
                allow_failure: j.allow_failure,
                needs: j.needs,
            })
            .collect(),
    }))
}

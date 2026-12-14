//! Webhooks (HOOK-1): project hooks (Maintainer) and group hooks (Owner), their delivery
//! log, test and redeliver, the push event, and the administrator's outbound request
//! allowlist.
//!
//! Events are queued in the transaction of the change (`bigit_db::webhooks::emit*`,
//! database triggers for CI); the worker builds the payload once, signs it per hook and
//! sends it through `SafeClient`. Secrets are sealed with the master key, never returned,
//! never logged and never written to the audit log.
use crate::identity::{AdminSudo, Authorized as Identity};
use crate::namespaces::{Authorized, Bucket};
use axum::{
    Json, Router,
    extract::{Path, Query},
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use bigit_core::net::{self, Allowlist, target};
use bigit_core::webhooks::{self as rules, Event, Strategy};
use bigit_db::{PgPool, webhooks as db};
use bigit_server::integrations as api;
use serde::Deserialize;
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, Status>;
const BAD: Status = Status::BAD_REQUEST;
const DENIED: Status = Status::FORBIDDEN;
const HIDDEN: Status = Status::NOT_FOUND;
const CONFLICT: Status = Status::CONFLICT;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;
const OWNER: i16 = 50;
const NAME_MAX: usize = 255;
const DESCRIPTION_MAX: usize = 2048;

fn internal<E: std::fmt::Display>(e: E) -> Status {
    tracing::error!(error = %e, "webhook request failed");
    ERROR
}

pub fn register(mut app: Router) -> Router {
    app = api::project_hooks(app, project_hooks);
    app = api::create_project_hook(app, create_project_hook);
    app = api::project_hook(app, project_hook);
    app = api::update_project_hook(app, update_project_hook);
    app = api::delete_project_hook(app, delete_project_hook);
    app = api::test_project_hook(app, test_project_hook);
    app = api::project_hook_deliveries(app, project_deliveries);
    app = api::project_hook_delivery(app, project_delivery);
    app = api::redeliver_project_hook(app, redeliver_project);
    app = api::group_hooks(app, group_hooks);
    app = api::create_group_hook(app, create_group_hook);
    app = api::group_hook(app, group_hook);
    app = api::update_group_hook(app, update_group_hook);
    app = api::delete_group_hook(app, delete_group_hook);
    app = api::test_group_hook(app, test_group_hook);
    app = api::group_hook_deliveries(app, group_deliveries);
    app = api::group_hook_delivery(app, group_delivery);
    app = api::redeliver_group_hook(app, redeliver_group);
    app = api::outbound_requests(app, outbound_requests);
    api::update_outbound_requests(app, update_outbound_requests)
}

/// Where hooks live and who manages them.
struct Scope {
    kind: &'static str,
    id: i64,
    /// The project of project hooks; group hooks test with the newest project below.
    project: Option<i64>,
    namespace_id: i64,
}

/// Project hooks: Maintainer. Hidden projects are 404, lower roles 403, and changes to
/// archived projects 409.
async fn project_scope(a: &Authorized, id: &str, write: bool) -> Result<Scope> {
    let key = crate::namespaces::lookup(id)?;
    let p = bigit_db::namespaces::project(&a.pool, a.viewer, key)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if !rules::can_manage(p.level, false) {
        return Err(
            if crate::namespaces::readable(&a.pool, a.viewer, "project", p.id)
                .await
                .is_ok()
            {
                DENIED
            } else {
                HIDDEN
            },
        );
    }
    if write && p.archived {
        return Err(CONFLICT);
    }
    Ok(Scope {
        kind: "project",
        id: p.id,
        project: Some(p.id),
        namespace_id: p.namespace_id,
    })
}

/// Group hooks: Owner.
async fn group_scope(a: &Authorized, id: &str) -> Result<Scope> {
    let g = crate::ci::manage::group(a, id, OWNER).await?;
    Ok(Scope {
        kind: "group",
        id: g.id,
        project: None,
        namespace_id: g.namespace_id,
    })
}

/// The instance's allowlist: `BIGIT__OUTBOUND_ALLOWLIST` plus the administrator's list.
pub(crate) async fn allowlist(pool: &PgPool) -> Result<Allowlist> {
    let env = net::env_allowlist().map_err(internal)?;
    let stored = db::outbound_allowlist(pool).await.map_err(internal)?;
    let stored = Allowlist::parse(stored.iter().map(String::as_str)).map_err(internal)?;
    Ok(env.merged(&stored))
}

/// A URL a hook may use: https (http only when allowlisted), no credentials, and no
/// local or private destination unless allowlisted. Names are resolved again, and every
/// address checked, on each delivery.
fn checked_url(raw: &str, allow: &Allowlist) -> Result<String> {
    let url = target::parse(raw).map_err(|_| BAD)?;
    target::precheck(&url, allow).map_err(|_| BAD)?;
    Ok(url.to_string())
}

fn host_of(url: &str) -> String {
    target::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default()
}

fn view(h: db::Hook) -> api::Hook {
    let has = |e: Event| h.events.iter().any(|x| x == e.field());
    let (project_id, group_id) = if h.scope_type == "project" {
        (Some(h.scope_id), None)
    } else {
        (None, Some(h.scope_id))
    };
    api::Hook {
        id: h.id,
        url: h.url.clone(),
        name: h.name.clone(),
        description: h.description.clone(),
        project_id,
        group_id,
        push_events: has(Event::Push),
        tag_push_events: has(Event::TagPush),
        issues_events: has(Event::Issues),
        confidential_issues_events: has(Event::ConfidentialIssues),
        merge_requests_events: has(Event::MergeRequests),
        note_events: has(Event::Note),
        confidential_note_events: has(Event::ConfidentialNote),
        pipeline_events: has(Event::Pipeline),
        job_events: has(Event::Job),
        push_events_branch_filter: h.push_events_branch_filter,
        branch_filter_strategy: h.branch_filter_strategy,
        active: h.active,
        alert_status: rules::alert_status(h.recent_failures, h.paused).into(),
        disabled_until: h.disabled_until,
        recent_failures: h.recent_failures,
        created_at: h.created_at,
        updated_at: h.updated_at,
    }
}

/// Every field of a hook after a create or update, validated.
struct Fields {
    url: String,
    name: String,
    description: String,
    events: Vec<String>,
    strategy: String,
    filter: String,
    active: bool,
}

/// The event flags of a request, over the current values.
type Flags = [Option<bool>; 9];

fn flags_create(c: &api::CreateHook) -> Flags {
    [
        c.push_events,
        c.tag_push_events,
        c.issues_events,
        c.confidential_issues_events,
        c.note_events,
        c.confidential_note_events,
        c.merge_requests_events,
        c.pipeline_events,
        c.job_events,
    ]
}

fn flags_update(c: &api::UpdateHook) -> Flags {
    [
        c.push_events,
        c.tag_push_events,
        c.issues_events,
        c.confidential_issues_events,
        c.note_events,
        c.confidential_note_events,
        c.merge_requests_events,
        c.pipeline_events,
        c.job_events,
    ]
}

/// `Event::ALL` order: push, tag push, issues, confidential issues, note, confidential
/// note, merge requests, pipeline, job.
fn events(flags: Flags, current: &[String]) -> Vec<String> {
    Event::ALL
        .iter()
        .zip(flags)
        .filter(|(e, f)| f.unwrap_or_else(|| current.iter().any(|c| c == e.field())))
        .map(|(e, _)| e.field().to_owned())
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn validate(
    url: &str,
    name: &str,
    description: &str,
    events: Vec<String>,
    strategy: &str,
    filter: &str,
    active: bool,
    allow: &Allowlist,
) -> Result<Fields> {
    let url = checked_url(url, allow)?;
    if !rules::text_valid(name, NAME_MAX, false)
        || !rules::text_valid(description, DESCRIPTION_MAX, true)
    {
        return Err(BAD);
    }
    let parsed = Strategy::parse(strategy).ok_or(BAD)?;
    let filter = if parsed == Strategy::AllBranches {
        ""
    } else {
        filter
    };
    if !rules::filter_valid(parsed, filter) {
        return Err(BAD);
    }
    Ok(Fields {
        url,
        name: name.to_owned(),
        description: description.to_owned(),
        events,
        strategy: parsed.as_str().to_owned(),
        filter: filter.to_owned(),
        active,
    })
}

impl Fields {
    fn db(&self) -> db::HookFields<'_> {
        db::HookFields {
            url: &self.url,
            name: &self.name,
            description: &self.description,
            events: &self.events,
            branch_filter_strategy: &self.strategy,
            push_events_branch_filter: &self.filter,
            active: self.active,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    after: Option<i64>,
    per_page: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Before {
    before: Option<i64>,
    per_page: Option<i64>,
}

fn per_page(v: Option<i64>) -> i64 {
    v.unwrap_or(20).clamp(1, 100)
}

async fn list(pool: &PgPool, s: &Scope, q: Page) -> Result<Json<Vec<api::Hook>>> {
    let rows = db::hooks(
        pool,
        s.kind,
        s.id,
        q.after.unwrap_or(0),
        per_page(q.per_page),
    )
    .await
    .map_err(internal)?;
    Ok(Json(rows.into_iter().map(view).collect()))
}

async fn get_hook(pool: &PgPool, s: &Scope, hook: i64) -> Result<db::Hook> {
    db::hook(pool, s.kind, s.id, hook)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)
}

async fn create(a: &Authorized, s: &Scope, c: api::CreateHook) -> Result<Response> {
    if !rules::token_valid(&c.token) {
        return Err(BAD);
    }
    let allow = allowlist(&a.pool).await?;
    let mut flags = flags_create(&c);
    // GitLab's default: push events only.
    flags[0] = Some(flags[0].unwrap_or(true));
    let f = validate(
        &c.url,
        c.name.as_deref().unwrap_or_default(),
        c.description.as_deref().unwrap_or_default(),
        events(flags, &[]),
        c.branch_filter_strategy.as_deref().unwrap_or("wildcard"),
        c.push_events_branch_filter.as_deref().unwrap_or_default(),
        c.active.unwrap_or(true),
        &allow,
    )?;
    let key = crate::identity::master().await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    if db::lock_count(&mut tx, s.kind, s.id)
        .await
        .map_err(internal)?
        >= rules::MAX_HOOKS
    {
        return Err(CONFLICT);
    }
    let id = db::insert(&mut tx, s.kind, s.id, a.viewer, &f.db())
        .await
        .map_err(internal)?;
    let sealed = key
        .seal_column("webhooks", "secret_enc", id, c.token.as_bytes())
        .map_err(|_| ERROR)?;
    db::set_secret(&mut tx, id, &sealed)
        .await
        .map_err(internal)?;
    bigit_db::ci::audit(
        &mut tx,
        a.viewer,
        "webhook.create",
        "webhook",
        id,
        json!({"scope_type": s.kind, "scope_id": s.id, "host": host_of(&f.url), "events": f.events}),
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let hook = get_hook(&a.pool, s, id).await?;
    Ok((Status::CREATED, Json(view(hook))).into_response())
}

async fn update(
    a: &Authorized,
    s: &Scope,
    hook: i64,
    u: api::UpdateHook,
) -> Result<Json<api::Hook>> {
    let current = get_hook(&a.pool, s, hook).await?;
    if u.token.as_deref().is_some_and(|t| !rules::token_valid(t)) {
        return Err(BAD);
    }
    let allow = allowlist(&a.pool).await?;
    let f = validate(
        u.url.as_deref().unwrap_or(&current.url),
        u.name.as_deref().unwrap_or(&current.name),
        u.description.as_deref().unwrap_or(&current.description),
        events(flags_update(&u), &current.events),
        u.branch_filter_strategy
            .as_deref()
            .unwrap_or(&current.branch_filter_strategy),
        u.push_events_branch_filter
            .as_deref()
            .unwrap_or(&current.push_events_branch_filter),
        u.active.unwrap_or(current.active),
        &allow,
    )?;
    let key = crate::identity::master().await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    if !db::lock(&mut tx, s.kind, s.id, hook)
        .await
        .map_err(internal)?
    {
        return Err(HIDDEN);
    }
    db::update(&mut tx, hook, &f.db()).await.map_err(internal)?;
    if let Some(token) = &u.token {
        let sealed = key
            .seal_column("webhooks", "secret_enc", hook, token.as_bytes())
            .map_err(|_| ERROR)?;
        db::set_secret(&mut tx, hook, &sealed)
            .await
            .map_err(internal)?;
    }
    let mut changed = Vec::new();
    if f.url != current.url {
        changed.push("url");
    }
    if u.token.is_some() {
        changed.push("token");
    }
    if f.events != current.events {
        changed.push("events");
    }
    if f.active != current.active {
        changed.push("active");
    }
    if f.filter != current.push_events_branch_filter || f.strategy != current.branch_filter_strategy
    {
        changed.push("branch_filter");
    }
    if f.name != current.name || f.description != current.description {
        changed.push("name");
    }
    bigit_db::ci::audit(
        &mut tx,
        a.viewer,
        "webhook.update",
        "webhook",
        hook,
        json!({"scope_type": s.kind, "scope_id": s.id, "host": host_of(&f.url), "changed": changed}),
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(view(get_hook(&a.pool, s, hook).await?)))
}

async fn remove(a: &Authorized, s: &Scope, hook: i64) -> Result<Status> {
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let url = db::delete(&mut tx, s.kind, s.id, hook)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    bigit_db::ci::audit(
        &mut tx,
        a.viewer,
        "webhook.delete",
        "webhook",
        hook,
        json!({"scope_type": s.kind, "scope_id": s.id, "host": host_of(&url)}),
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

fn event_name(field: &str) -> String {
    Event::parse(field).map_or("", Event::header).to_owned()
}

fn summary(d: db::DeliverySummary) -> api::HookDelivery {
    api::HookDelivery {
        id: d.id,
        hook_id: d.webhook_id,
        delivery_uuid: d.delivery_uuid,
        event_name: event_name(&d.event),
        event: d.event,
        trigger: d.trigger,
        attempt: d.attempt,
        status: d.status,
        url: d.request_url,
        response_status: d.response_status,
        error_class: d.error_class,
        duration_ms: d.duration_ms,
        created_at: d.created_at,
        delivered_at: d.delivered_at,
    }
}

/// Response headers shown for a destination reachable only through the allowlist.
const SAFE_RESPONSE_HEADERS: [&str; 3] = ["content-type", "content-length", "date"];

/// Whether a hook URL is reachable only because of the administrator's allowlist (a
/// literal internal address, a local name, plain HTTP or a privileged port). The worker
/// also decides this from the address that answered and then logs no response body; this
/// covers older log rows and names that are themselves allowlisted (WH-1).
fn internal_url(url: &str) -> bool {
    target::parse(url).map_or(true, |u| {
        u.scheme() != "https"
            || !u
                .port_or_known_default()
                .is_some_and(target::default_port_allowed)
            || target::precheck(&u, &Allowlist::default()).is_err()
    })
}

fn safe_headers(headers: Value) -> Value {
    match headers {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(k, _)| {
                    SAFE_RESPONSE_HEADERS
                        .iter()
                        .any(|s| k.eq_ignore_ascii_case(s))
                })
                .collect(),
        ),
        _ => Value::Null,
    }
}

fn detail(d: db::Delivery) -> api::HookDeliveryDetail {
    let internal = internal_url(&d.request_url);
    let (response_headers, response_body) = if internal {
        (d.response_headers.map(safe_headers), None)
    } else {
        (d.response_headers, d.response_body_excerpt)
    };
    api::HookDeliveryDetail {
        delivery: api::HookDelivery {
            id: d.id,
            hook_id: d.webhook_id,
            delivery_uuid: d.delivery_uuid,
            event_name: event_name(&d.event),
            event: d.event,
            trigger: d.trigger,
            attempt: d.attempt,
            status: d.status,
            url: d.request_url,
            response_status: d.response_status,
            error_class: d.error_class,
            duration_ms: d.duration_ms,
            created_at: d.created_at,
            delivered_at: d.delivered_at,
        },
        request_headers: d.request_headers,
        request_body: d.request_body,
        response_headers,
        response_body,
    }
}

async fn delivery_view(pool: &PgPool, hook: i64, id: i64) -> Result<api::HookDelivery> {
    let d = db::delivery(pool, hook, id)
        .await
        .map_err(internal)?
        .ok_or(ERROR)?;
    Ok(detail(d).delivery)
}

async fn deliveries(
    pool: &PgPool,
    s: &Scope,
    hook: i64,
    q: Before,
) -> Result<Json<Vec<api::HookDelivery>>> {
    get_hook(pool, s, hook).await?;
    let rows = db::deliveries(
        pool,
        hook,
        q.before.unwrap_or(i64::MAX),
        per_page(q.per_page),
    )
    .await
    .map_err(internal)?;
    Ok(Json(rows.into_iter().map(summary).collect()))
}

async fn one_delivery(
    pool: &PgPool,
    s: &Scope,
    hook: i64,
    id: i64,
) -> Result<Json<api::HookDeliveryDetail>> {
    get_hook(pool, s, hook).await?;
    let d = db::delivery(pool, hook, id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    Ok(Json(detail(d)))
}

/// Send a logged delivery again: the same body and delivery id, to the hook's current URL.
async fn redeliver(a: &Authorized, s: &Scope, hook: i64, id: i64) -> Result<Response> {
    let h = get_hook(&a.pool, s, hook).await?;
    let d = db::delivery(&a.pool, hook, id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if d.status == "pending" {
        return Err(CONFLICT);
    }
    a.limit(Bucket::WebhookTest).await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let new = db::queue_delivery(
        &mut tx,
        &db::NewDelivery {
            webhook_id: hook,
            delivery_uuid: &d.delivery_uuid,
            event: &d.event,
            trigger: "redelivery",
            attempt: 1,
            source_job_id: None,
            url: &h.url,
            body: &d.request_body,
            delay: 0,
        },
    )
    .await
    .map_err(internal)?
    .ok_or(ERROR)?;
    tx.commit().await.map_err(internal)?;
    let view = delivery_view(&a.pool, hook, new).await?;
    Ok((Status::CREATED, Json(view)).into_response())
}

/// Queue a test delivery of `trigger` built from the newest matching object (GitLab's
/// "Test" button); the worker sends it even to paused or inactive hooks.
async fn test(a: &Authorized, s: &Scope, hook: i64, trigger: &str) -> Result<Response> {
    let h = get_hook(&a.pool, s, hook).await?;
    let event = Event::parse(trigger).ok_or(BAD)?;
    a.limit(Bucket::WebhookTest).await?;
    let project = match s.project {
        Some(p) => p,
        None => db::group_sample_project(&a.pool, s.namespace_id)
            .await
            .map_err(internal)?
            .ok_or(BAD)?,
    };
    let urls = urls();
    let payload = match event {
        Event::Push | Event::TagPush => {
            let data = sample_push(&a.pool, project, event == Event::TagPush)
                .await?
                .ok_or(BAD)?;
            db::push_payload(&a.pool, &urls, project, a.viewer, &data)
                .await
                .map_err(internal)?
        }
        _ => {
            let id = db::sample(&a.pool, project, event.field())
                .await
                .map_err(internal)?
                .ok_or(BAD)?;
            let mut data = json!({"event": event.field(), "actor_id": a.viewer, "action": "open"});
            match event {
                Event::Issues | Event::ConfidentialIssues => data["issue_id"] = id.into(),
                Event::MergeRequests => data["mr_id"] = id.into(),
                Event::Note | Event::ConfidentialNote => data["note_id"] = id.into(),
                Event::Pipeline | Event::Job => {
                    let kind = if event == Event::Pipeline {
                        "pipeline"
                    } else {
                        "job"
                    };
                    let status = db::ci_status(&a.pool, kind, id)
                        .await
                        .map_err(internal)?
                        .ok_or(BAD)?;
                    data["object_id"] = id.into();
                    data["status"] = status.into();
                }
                Event::Push | Event::TagPush => {}
            }
            db::event_payload(&a.pool, &urls, &data)
                .await
                .map_err(internal)?
        }
    }
    .ok_or(BAD)?;
    let body = serde_json::to_string(&payload).map_err(internal)?;
    let uuid = uuid::Uuid::new_v4().to_string();
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let id = db::queue_delivery(
        &mut tx,
        &db::NewDelivery {
            webhook_id: hook,
            delivery_uuid: &uuid,
            event: event.field(),
            trigger: "test",
            attempt: 1,
            source_job_id: None,
            url: &h.url,
            body: &body,
            delay: 0,
        },
    )
    .await
    .map_err(internal)?
    .ok_or(ERROR)?;
    tx.commit().await.map_err(internal)?;
    let view = delivery_view(&a.pool, hook, id).await?;
    Ok((Status::CREATED, Json(view)).into_response())
}

pub(crate) fn urls() -> db::Urls {
    db::Urls::from_origin(&bigit_mail::origin())
}

// ---------------------------------------------------------------------------------------
// Handlers.

async fn project_hooks(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<Page>,
) -> Result<Json<Vec<api::Hook>>> {
    let s = project_scope(&a, &id, false).await?;
    list(&a.pool, &s, q).await
}
async fn create_project_hook(
    a: Authorized,
    Path(id): Path<String>,
    Json(c): Json<api::CreateHook>,
) -> Result<Response> {
    let s = project_scope(&a, &id, true).await?;
    create(&a, &s, c).await
}
async fn project_hook(
    a: Authorized,
    Path((id, hook)): Path<(String, i64)>,
) -> Result<Json<api::Hook>> {
    let s = project_scope(&a, &id, false).await?;
    Ok(Json(view(get_hook(&a.pool, &s, hook).await?)))
}
async fn update_project_hook(
    a: Authorized,
    Path((id, hook)): Path<(String, i64)>,
    Json(u): Json<api::UpdateHook>,
) -> Result<Json<api::Hook>> {
    let s = project_scope(&a, &id, true).await?;
    update(&a, &s, hook, u).await
}
async fn delete_project_hook(
    a: Authorized,
    Path((id, hook)): Path<(String, i64)>,
) -> Result<Status> {
    let s = project_scope(&a, &id, true).await?;
    remove(&a, &s, hook).await
}
async fn test_project_hook(
    a: Authorized,
    Path((id, hook, trigger)): Path<(String, i64, String)>,
) -> Result<Response> {
    let s = project_scope(&a, &id, false).await?;
    test(&a, &s, hook, &trigger).await
}
async fn project_deliveries(
    a: Authorized,
    Path((id, hook)): Path<(String, i64)>,
    Query(q): Query<Before>,
) -> Result<Json<Vec<api::HookDelivery>>> {
    let s = project_scope(&a, &id, false).await?;
    deliveries(&a.pool, &s, hook, q).await
}
async fn project_delivery(
    a: Authorized,
    Path((id, hook, delivery)): Path<(String, i64, i64)>,
) -> Result<Json<api::HookDeliveryDetail>> {
    let s = project_scope(&a, &id, false).await?;
    one_delivery(&a.pool, &s, hook, delivery).await
}
async fn redeliver_project(
    a: Authorized,
    Path((id, hook, delivery)): Path<(String, i64, i64)>,
) -> Result<Response> {
    let s = project_scope(&a, &id, false).await?;
    redeliver(&a, &s, hook, delivery).await
}
async fn group_hooks(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<Page>,
) -> Result<Json<Vec<api::Hook>>> {
    let s = group_scope(&a, &id).await?;
    list(&a.pool, &s, q).await
}
async fn create_group_hook(
    a: Authorized,
    Path(id): Path<String>,
    Json(c): Json<api::CreateHook>,
) -> Result<Response> {
    let s = group_scope(&a, &id).await?;
    create(&a, &s, c).await
}
async fn group_hook(
    a: Authorized,
    Path((id, hook)): Path<(String, i64)>,
) -> Result<Json<api::Hook>> {
    let s = group_scope(&a, &id).await?;
    Ok(Json(view(get_hook(&a.pool, &s, hook).await?)))
}
async fn update_group_hook(
    a: Authorized,
    Path((id, hook)): Path<(String, i64)>,
    Json(u): Json<api::UpdateHook>,
) -> Result<Json<api::Hook>> {
    let s = group_scope(&a, &id).await?;
    update(&a, &s, hook, u).await
}
async fn delete_group_hook(a: Authorized, Path((id, hook)): Path<(String, i64)>) -> Result<Status> {
    let s = group_scope(&a, &id).await?;
    remove(&a, &s, hook).await
}
async fn test_group_hook(
    a: Authorized,
    Path((id, hook, trigger)): Path<(String, i64, String)>,
) -> Result<Response> {
    let s = group_scope(&a, &id).await?;
    test(&a, &s, hook, &trigger).await
}
async fn group_deliveries(
    a: Authorized,
    Path((id, hook)): Path<(String, i64)>,
    Query(q): Query<Before>,
) -> Result<Json<Vec<api::HookDelivery>>> {
    let s = group_scope(&a, &id).await?;
    deliveries(&a.pool, &s, hook, q).await
}
async fn group_delivery(
    a: Authorized,
    Path((id, hook, delivery)): Path<(String, i64, i64)>,
) -> Result<Json<api::HookDeliveryDetail>> {
    let s = group_scope(&a, &id).await?;
    one_delivery(&a.pool, &s, hook, delivery).await
}
async fn redeliver_group(
    a: Authorized,
    Path((id, hook, delivery)): Path<(String, i64, i64)>,
) -> Result<Response> {
    let s = group_scope(&a, &id).await?;
    redeliver(&a, &s, hook, delivery).await
}

async fn outbound_requests(a: Identity<AdminSudo>) -> Result<Json<api::OutboundRequests>> {
    a.principal()?;
    let entries = db::outbound_allowlist(&a.pool).await.map_err(internal)?;
    Ok(Json(api::OutboundRequests {
        outbound_local_requests_allowlist: entries,
    }))
}

async fn update_outbound_requests(
    a: Identity<AdminSudo>,
    Json(body): Json<api::OutboundRequests>,
) -> Result<Json<api::OutboundRequests>> {
    let actor = a.principal()?.user_id;
    let entries: Vec<String> = body
        .outbound_local_requests_allowlist
        .iter()
        .map(|e| e.trim().to_owned())
        .filter(|e| !e.is_empty())
        .collect();
    Allowlist::parse(entries.iter().map(String::as_str)).map_err(|_| BAD)?;
    db::set_outbound_allowlist(&a.pool, actor, &entries)
        .await
        .map_err(internal)?;
    Ok(Json(api::OutboundRequests {
        outbound_local_requests_allowlist: entries,
    }))
}

// ---------------------------------------------------------------------------------------
// Push events.

const ZERO: &str = bigit_core::refs::ZERO;
/// GitLab sends at most 20 commits per push event.
const MAX_PUSH_COMMITS: usize = 20;

/// Queue push and tag push events after a push (never fails the push).
pub(crate) async fn pushed(pool: &PgPool, input: &bigit_server::repository::HookInput) {
    for u in &input.updates {
        let Some((kind, name)) = bigit_core::refs::parse(&u.ref_name) else {
            continue;
        };
        let tag = kind == "tag";
        let event = if tag { Event::TagPush } else { Event::Push };
        match db::wanted(pool, input.project_id, event.field()).await {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => {
                tracing::warn!(error = %e, "webhook lookup failed");
                continue;
            }
        }
        let data = match push_data(
            pool,
            input.project_id,
            &u.ref_name,
            name,
            tag,
            &u.old_sha,
            &u.new_sha,
        )
        .await
        {
            Ok(Some(data)) => data,
            Ok(None) => continue,
            Err(status) => {
                tracing::warn!(status = status.as_u16(), "push event not built");
                continue;
            }
        };
        let result = async {
            let mut conn = pool.acquire().await?;
            db::emit(
                &mut conn,
                input.project_id,
                event.field(),
                json!({"actor_id": input.user_id, "push": data}),
            )
            .await
        }
        .await;
        if let Err(e) = result {
            tracing::warn!(error = %e, "push event not queued");
        }
    }
}

/// A test push: the default branch's newest commits (or the newest tag).
async fn sample_push(pool: &PgPool, project: i64, tag: bool) -> Result<Option<Value>> {
    let Some(p) = bigit_db::search::project_doc(pool, project)
        .await
        .map_err(internal)?
    else {
        return Ok(None);
    };
    let branch = p.default_branch.clone();
    let found = crate::refs::storage::run(move || {
        let root = crate::refs::storage::root(project)?;
        let spec = if tag {
            "refs/tags".to_owned()
        } else {
            format!("refs/heads/{branch}")
        };
        let out = bigit_git::read::bounded(
            bigit_git::repo::command(&root).args([
                "for-each-ref",
                "--count=1",
                "--sort=-creatordate",
                "--format=%(refname) %(objectname)",
                &spec,
            ]),
            4096,
        )
        .map_err(|_| ERROR)?;
        let line = String::from_utf8_lossy(&out).trim().to_owned();
        Ok(line
            .split_once(' ')
            .map(|(r, sha)| (r.to_owned(), sha.to_owned())))
    })
    .await?;
    let Some((ref_name, sha)) = found else {
        return Ok(None);
    };
    let Some((_, name)) = bigit_core::refs::parse(&ref_name) else {
        return Ok(None);
    };
    let name = name.to_owned();
    push_data(pool, project, &ref_name, &name, tag, ZERO, &sha).await
}

/// The git half of a push event: refs, commits (oldest first, at most 20) with their
/// changed files.
async fn push_data(
    pool: &PgPool,
    project: i64,
    ref_name: &str,
    name: &str,
    tag: bool,
    before: &str,
    after: &str,
) -> Result<Option<Value>> {
    let Some(p) = bigit_db::search::project_doc(pool, project)
        .await
        .map_err(internal)?
    else {
        return Ok(None);
    };
    let protected = crate::ci::ref_access(pool, project, name, tag, 0)
        .await
        .map(|r| r.protected)
        .unwrap_or(false);
    let web = format!("{}/{}", bigit_mail::origin(), p.full_path);
    let (old, new, default_branch) = (before.to_owned(), after.to_owned(), p.default_branch);
    let name_owned = name.to_owned();
    let (commits, total) = crate::refs::storage::run(move || {
        if new == ZERO {
            return Ok((Vec::new(), 0));
        }
        let root = crate::refs::storage::root(project)?;
        let reader = bigit_git::read::Reader::open(&root).map_err(|_| ERROR)?;
        let range = if old != ZERO {
            format!("{old}..{new}")
        } else {
            // A new ref: the commits not on the default branch (all of them for the
            // default branch itself).
            match reader.resolve(&format!("refs/heads/{default_branch}")) {
                Ok(base) if tag || name_owned != default_branch => format!("{base}..{new}"),
                _ => new.clone(),
            }
        };
        let total = bigit_git::read::bounded(
            bigit_git::repo::command(&root).args(["rev-list", "--count", &range, "--"]),
            64,
        )
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o).trim().parse::<i64>().ok())
        .unwrap_or(0);
        let mut list = reader
            .commits(&range, None, 0, MAX_PUSH_COMMITS, None, None)
            .unwrap_or_default();
        list.reverse();
        let commits = list
            .iter()
            .map(|c| {
                let (added, modified, removed) = changed_files(&root, &c.id);
                json!({
                    "id": c.id,
                    "message": c.message,
                    "title": c.message.lines().next().unwrap_or_default(),
                    "timestamp": c.authored_at,
                    "url": format!("{web}/-/commit/{}", c.id),
                    "author": {"name": c.author_name, "email": c.author_email},
                    "added": added,
                    "modified": modified,
                    "removed": removed,
                })
            })
            .collect::<Vec<_>>();
        Ok((commits, total))
    })
    .await?;
    let kind = if tag { "tag_push" } else { "push" };
    Ok(Some(json!({
        "object_kind": kind,
        "event_name": kind,
        "before": before,
        "after": after,
        "ref": ref_name,
        "ref_protected": protected,
        "checkout_sha": if after == ZERO { Value::Null } else { after.into() },
        "message": Value::Null,
        "commits": commits,
        "total_commits_count": total,
        "push_options": {},
    })))
}

/// Files a commit added, modified and removed (empty when the diff is too large).
fn changed_files(root: &std::path::Path, sha: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (mut added, mut modified, mut removed) = (Vec::new(), Vec::new(), Vec::new());
    let Ok(out) = bigit_git::read::bounded(
        bigit_git::repo::command(root).args([
            "diff-tree",
            "--no-commit-id",
            "--name-status",
            "--no-renames",
            "--root",
            "-r",
            "-z",
            sha,
        ]),
        256 * 1024,
    ) else {
        return (added, modified, removed);
    };
    let mut parts = out.split(|b| *b == 0);
    while let (Some(status), Some(path)) = (parts.next(), parts.next()) {
        let path = String::from_utf8_lossy(path).into_owned();
        match status.first() {
            Some(b'A') => added.push(path),
            Some(b'D') => removed.push(path),
            Some(_) => modified.push(path),
            None => {}
        }
    }
    (added, modified, removed)
}

#[cfg(test)]
pub(crate) mod tests;

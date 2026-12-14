//! Repository mirroring (REPO-8): one pull mirror and up to ten push mirrors per project,
//! managed by Maintainers (audited), run by a server task (the repositories live on the
//! server's volume) on a schedule, after every push (push mirrors) and on "sync now".
//!
//! Remote Git runs through `bigit_git::remote`: the URL is vetted with `SafeClient`'s
//! rules (`vet`), Git is pinned to the vetted addresses, never follows redirects and only
//! speaks HTTPS (HTTP for allowlisted destinations). Credentials are sealed with the
//! master key per mirror row, never returned or logged, and handed to Git in a header.
//! Status and errors are fixed messages: nothing the remote says is stored.
use crate::namespaces::{Authorized, Bucket};
use axum::{
    Json, Router,
    extract::Path,
    http::{HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use bigit_core::net::{Allowlist, SafeClient, client::Limits, target};
use bigit_db::{PgPool, mirrors as db};
use bigit_git::remote::{self, Credentials, RefChange, Remote, RemoteError};
use bigit_server::remotes as api;
use bigit_server::repository::{HookInput, RefUpdate};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path as FsPath, sync::Arc, time::Duration};

type Result<T> = std::result::Result<T, Status>;
const BAD: Status = Status::BAD_REQUEST;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;
const MAINTAINER: i16 = 40;
const MAX_PUSH_MIRRORS: i64 = 10;
/// Seconds between two manual syncs of one mirror.
const SYNC_GAP: i32 = 60;
/// A run's lease; the Git deadline is shorter.
const LEASE: i32 = 900;
const PARALLEL_RUNS: usize = 4;

fn internal<E: std::fmt::Display>(e: E) -> Status {
    tracing::error!(error = %e, "mirror request failed");
    ERROR
}

pub fn register(mut app: Router) -> Router {
    app = api::mirrors(app, list);
    app = api::create_mirror(app, create);
    app = api::mirror(app, show);
    app = api::update_mirror(app, update);
    app = api::delete_mirror(app, delete);
    api::sync_mirror(app, sync)
}

fn view(m: db::Mirror) -> api::Mirror {
    api::Mirror {
        id: m.id,
        project_id: m.project_id,
        direction: m.direction,
        url: m.url,
        auth_method: m.auth_method,
        credentials_set: m.credentials_set,
        enabled: m.enabled,
        only_protected_branches: m.only_protected_branches,
        keep_divergent_refs: m.keep_divergent_refs,
        mirror_overwrites_diverged_branches: m.overwrite_diverged_branches,
        mirror_trigger_builds: m.trigger_builds,
        interval_minutes: m.interval_minutes,
        update_status: m.update_status,
        last_error: m.last_error,
        last_update_started_at: m.last_update_started_at,
        last_update_at: m.last_update_at,
        last_successful_update_at: m.last_successful_update_at,
        next_run_at: m.next_run_at,
        created_at: m.created_at,
    }
}

/// Reading mirrors needs Maintainer too: they reveal remote URLs.
async fn maintainer(a: &Authorized, id: &str) -> Result<i64> {
    let project = a.repository(id, 20).await?;
    if project.level < MAINTAINER {
        return Err(Status::FORBIDDEN);
    }
    Ok(project.id)
}

/// A remote URL a mirror or import may use: http(s), no credentials, query or fragment,
/// and no local, private or non-standard destination unless allowlisted.
pub(crate) fn checked_url(raw: &str, allow: &Allowlist) -> Result<String> {
    let url = target::parse(raw).map_err(|_| BAD)?;
    if url.query().is_some() || url.fragment().is_some() || url.as_str().len() > 2048 {
        return Err(BAD);
    }
    target::precheck(&url, allow).map_err(|_| BAD)?;
    // Plain HTTP only to an allowlisted name (a literal address was checked above).
    if url.scheme() == "http"
        && target::literal(&url).is_none()
        && !url.host_str().is_some_and(|h| allow.names(h))
    {
        return Err(BAD);
    }
    Ok(url.to_string())
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Secret {
    pub(crate) username: String,
    pub(crate) password: String,
}

/// Validated credentials: username (default `oauth2`, as for tokens) and password.
pub(crate) fn credentials(
    username: Option<&str>,
    password: Option<&str>,
) -> Result<Option<Secret>> {
    let Some(password) = password else {
        return if username.is_some() {
            Err(BAD)
        } else {
            Ok(None)
        };
    };
    let username = username.unwrap_or("oauth2");
    if username.is_empty()
        || username.len() > 255
        || username.contains(':')
        || username.chars().any(char::is_control)
        || password.is_empty()
        || password.len() > 1024
        || password.chars().any(char::is_control)
    {
        return Err(BAD);
    }
    Ok(Some(Secret {
        username: username.to_owned(),
        password: password.to_owned(),
    }))
}

pub(crate) fn seal(
    key: &bigit_crypto::MasterKey,
    table: &str,
    row: i64,
    secret: &Secret,
) -> std::result::Result<Vec<u8>, ()> {
    let plain = serde_json::to_vec(secret).map_err(|_| ())?;
    key.seal_column(table, "credentials_enc", row, &plain)
        .map_err(|_| ())
}

pub(crate) fn unseal(
    key: &bigit_crypto::MasterKey,
    table: &str,
    row: i64,
    sealed: &[u8],
) -> Option<Credentials> {
    let plain = key
        .open_column(table, "credentials_enc", row, sealed)
        .ok()?;
    let secret: Secret = serde_json::from_slice(&plain).ok()?;
    Some(Credentials {
        username: secret.username,
        password: SecretString::from(secret.password),
    })
}

fn interval(minutes: Option<i32>) -> Result<i32> {
    let minutes = minutes.unwrap_or(30);
    (5..=1440).contains(&minutes).then_some(minutes).ok_or(BAD)
}

async fn list(a: Authorized, Path(id): Path<String>) -> Result<Json<Vec<api::Mirror>>> {
    let project = maintainer(&a, &id).await?;
    let rows = db::list(&a.pool, project, 0, 100).await.map_err(internal)?;
    Ok(Json(rows.into_iter().map(view).collect()))
}

async fn show(a: Authorized, Path((id, mirror)): Path<(String, i64)>) -> Result<Json<api::Mirror>> {
    let project = maintainer(&a, &id).await?;
    let row = db::get(&a.pool, project, mirror)
        .await
        .map_err(internal)?
        .ok_or(Status::NOT_FOUND)?;
    Ok(Json(view(row)))
}

async fn create(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::CreateMirror>,
) -> Result<Json<api::Mirror>> {
    let project = a.repository(&id, MAINTAINER).await?.id;
    if !matches!(input.direction.as_str(), "pull" | "push") {
        return Err(BAD);
    }
    let allow = crate::webhooks::allowlist(&a.pool).await?;
    let url = checked_url(&input.url, &allow)?;
    let auth_method = input
        .auth_method
        .as_deref()
        .unwrap_or(if input.password.is_some() {
            "password"
        } else {
            "none"
        });
    let secret = credentials(input.username.as_deref(), input.password.as_deref())?;
    match (auth_method, &secret) {
        ("none", None) | ("password", Some(_)) => {}
        _ => return Err(BAD),
    }
    if input.direction == "push"
        && db::count(&a.pool, project, "push")
            .await
            .map_err(internal)?
            >= MAX_PUSH_MIRRORS
    {
        return Err(Status::UNPROCESSABLE_ENTITY);
    }
    let key = crate::identity::master().await?;
    let new = db::NewMirror {
        direction: input.direction.clone(),
        url,
        auth_method: auth_method.to_owned(),
        enabled: input.enabled.unwrap_or(true),
        only_protected_branches: input.only_protected_branches.unwrap_or(false),
        keep_divergent_refs: input.keep_divergent_refs.unwrap_or(false),
        overwrite_diverged_branches: input.mirror_overwrites_diverged_branches.unwrap_or(false),
        trigger_builds: input.mirror_trigger_builds.unwrap_or(false),
        interval_minutes: interval(input.interval_minutes)?,
    };
    let sealer = |row: i64| match &secret {
        Some(s) => seal(key, "mirrors", row, s).map(Some),
        None => Ok(None),
    };
    let created = db::create(&a.pool, a.viewer, project, &new, &sealer)
        .await
        .map_err(internal)?
        .ok_or(Status::CONFLICT)?;
    let row = db::get(&a.pool, project, created)
        .await
        .map_err(internal)?
        .ok_or(ERROR)?;
    Ok(Json(view(row)))
}

async fn update(
    a: Authorized,
    Path((id, mirror)): Path<(String, i64)>,
    Json(input): Json<api::UpdateMirror>,
) -> Result<Json<api::Mirror>> {
    let project = a.repository(&id, MAINTAINER).await?.id;
    let current = db::get(&a.pool, project, mirror)
        .await
        .map_err(internal)?
        .ok_or(Status::NOT_FOUND)?;
    let url = match &input.url {
        Some(raw) => {
            let allow = crate::webhooks::allowlist(&a.pool).await?;
            Some(checked_url(raw, &allow)?)
        }
        None => None,
    };
    if let Some(method) = &input.auth_method
        && !matches!(method.as_str(), "none" | "password")
    {
        return Err(BAD);
    }
    let secret = credentials(input.username.as_deref(), input.password.as_deref())?;
    let method = input
        .auth_method
        .clone()
        .or_else(|| secret.as_ref().map(|_| "password".to_owned()))
        .unwrap_or(current.auth_method.clone());
    // Credentials are bound to their destination: a new URL or method needs them again.
    let rebind = url.as_ref().is_some_and(|u| *u != current.url) || method != current.auth_method;
    let credentials_change = match (method.as_str(), &secret) {
        ("none", None) => rebind || current.credentials_set,
        ("none", Some(_)) => return Err(BAD),
        ("password", Some(_)) => true,
        ("password", None) if rebind || !current.credentials_set => return Err(BAD),
        _ => false,
    };
    let change = db::MirrorChange {
        url,
        auth_method: Some(method),
        enabled: input.enabled,
        only_protected_branches: input.only_protected_branches,
        keep_divergent_refs: input.keep_divergent_refs,
        overwrite_diverged_branches: input.mirror_overwrites_diverged_branches,
        trigger_builds: input.mirror_trigger_builds,
        interval_minutes: input
            .interval_minutes
            .map(|m| interval(Some(m)))
            .transpose()?,
    };
    let key = crate::identity::master().await?;
    let sealer = |row: i64| match &secret {
        Some(s) => seal(key, "mirrors", row, s).map(Some),
        None => Ok(None),
    };
    let found = db::update(
        &a.pool,
        a.viewer,
        project,
        mirror,
        &change,
        credentials_change.then_some(&sealer as db::Seal<'_>),
    )
    .await
    .map_err(internal)?;
    if !found {
        return Err(Status::NOT_FOUND);
    }
    let row = db::get(&a.pool, project, mirror)
        .await
        .map_err(internal)?
        .ok_or(Status::NOT_FOUND)?;
    Ok(Json(view(row)))
}

async fn delete(a: Authorized, Path((id, mirror)): Path<(String, i64)>) -> Result<Status> {
    let project = a.repository(&id, MAINTAINER).await?.id;
    if db::delete(&a.pool, a.viewer, project, mirror)
        .await
        .map_err(internal)?
    {
        Ok(Status::NO_CONTENT)
    } else {
        Err(Status::NOT_FOUND)
    }
}

async fn sync(a: Authorized, Path((id, mirror)): Path<(String, i64)>) -> Result<Response> {
    let project = a.repository(&id, MAINTAINER).await?.id;
    a.limit(Bucket::MirrorSync).await?;
    match db::request_sync(&a.pool, project, mirror, SYNC_GAP)
        .await
        .map_err(internal)?
    {
        db::Sync::Scheduled => Ok(Status::ACCEPTED.into_response()),
        db::Sync::NotFound => Err(Status::NOT_FOUND),
        db::Sync::Disabled => Err(Status::CONFLICT),
        db::Sync::TooSoon(wait) => {
            let mut response = Status::TOO_MANY_REQUESTS.into_response();
            if let Ok(value) = HeaderValue::from_str(&wait.to_string()) {
                response.headers_mut().insert(header::RETRY_AFTER, value);
            }
            Ok(response)
        }
    }
}

/// After refs changed by a push (or a pull mirror): run the push mirrors.
pub(crate) async fn pushed(pool: &PgPool, project: i64) {
    if let Err(e) = db::schedule_push(pool, project).await {
        tracing::warn!(error = %e, project, "push mirrors not scheduled");
    }
}

/// The client used to vet remote destinations and call remote APIs.
pub(crate) async fn client(pool: &PgPool) -> anyhow::Result<SafeClient> {
    static BASE: std::sync::OnceLock<SafeClient> = std::sync::OnceLock::new();
    let base = match BASE.get() {
        Some(base) => base.clone(),
        None => {
            let created = SafeClient::new(
                Allowlist::default(),
                Limits {
                    connect_timeout: Duration::from_secs(10),
                    timeout: Duration::from_secs(60),
                    max_response_bytes: 16 * 1024 * 1024,
                    max_redirects: 3,
                    max_headers: 100,
                },
                &[],
            )?
            .with_user_agent(concat!("BiGit-Importer/", env!("CARGO_PKG_VERSION")));
            BASE.get_or_init(|| created).clone()
        }
    };
    let allow = crate::webhooks::allowlist(pool)
        .await
        .map_err(|s| anyhow::anyhow!("allowlist unavailable: {s}"))?;
    Ok(base.with_allowlist(allow))
}

/// Vets `url` and builds the pinned remote.
pub(crate) async fn remote(
    client: &SafeClient,
    url: &str,
    credentials: Option<&Credentials>,
) -> std::result::Result<Remote, RemoteError> {
    let url = target::parse(url).map_err(|_| RemoteError::Invalid)?;
    let (port, addresses) = client.vet(&url).await.map_err(|e| match e.class() {
        "timeout" => RemoteError::Timeout,
        "connect" => RemoteError::Connect,
        _ => RemoteError::Invalid,
    })?;
    // `vet` only lets plain HTTP through for allowlisted destinations.
    let plain = url.scheme() == "http";
    Remote::new(&url, port, &addresses, plain, credentials)
}

/// Git limits for mirror and import transfers (`BIGIT__MIRROR__MAX_BYTES`, default 2 GiB).
pub(crate) fn git_limits() -> remote::Limits {
    let max_bytes = std::env::var("BIGIT__MIRROR__MAX_BYTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|v| *v > 0)
        .unwrap_or(2 << 30);
    remote::Limits {
        timeout: Duration::from_secs(600),
        max_bytes,
    }
}

/// Runs due mirrors until shutdown, a few at a time.
pub(crate) fn spawn(pool: PgPool) {
    // GIT-1: say at startup when remote operations will be refused.
    tokio::spawn(async {
        if !tokio::task::spawn_blocking(remote::git_version_supported)
            .await
            .unwrap_or(false)
        {
            tracing::error!(
                git = remote::git_version().unwrap_or("unavailable"),
                "Git 2.37 or newer is required: mirrors and imports by URL are refused"
            );
        }
    });
    tokio::spawn(async move {
        let slots = Arc::new(tokio::sync::Semaphore::new(PARALLEL_RUNS));
        loop {
            let Ok(permit) = slots.clone().acquire_owned().await else {
                return;
            };
            let client = match client(&pool).await {
                Ok(client) => client,
                Err(e) => {
                    tracing::warn!(error = %e, "mirror runner idle");
                    drop(permit);
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    continue;
                }
            };
            match db::claim(&pool, LEASE).await {
                Ok(Some(claimed)) => {
                    let pool = pool.clone();
                    tokio::spawn(async move {
                        execute(&pool, &client, claimed).await;
                        drop(permit);
                    });
                }
                Ok(None) => {
                    drop(permit);
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
                Err(e) => {
                    drop(permit);
                    tracing::warn!(error = %e, "mirror claim failed");
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
            }
        }
    });
}

/// Claims and runs one due mirror (tests and the runner). Returns the mirror id.
#[cfg(test)]
pub(crate) async fn run_once(pool: &PgPool, client: &SafeClient) -> Option<i64> {
    let claimed = db::claim(pool, LEASE).await.ok()??;
    let id = claimed.id;
    execute(pool, client, claimed).await;
    Some(id)
}

enum Failure {
    Remote(RemoteError),
    Diverged(Vec<String>),
    Access,
    Internal,
}

impl Failure {
    fn message(&self) -> String {
        match self {
            Self::Remote(e) => e.to_string(),
            Self::Diverged(names) => {
                let mut text = format!("{} ref(s) diverged and were not updated: ", names.len());
                text.push_str(
                    &names
                        .iter()
                        .take(10)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", "),
                );
                if names.len() > 10 {
                    text.push_str(", ...");
                }
                text
            }
            Self::Access => "the mirror's creator can no longer write to the project".into(),
            Self::Internal => "the mirror could not be updated".into(),
        }
    }
}

async fn execute(pool: &PgPool, client: &SafeClient, claimed: db::Claimed) {
    let (id, run, project) = (claimed.id, claimed.run, claimed.project_id);
    let outcome = attempt(pool, client, &claimed).await;
    let error = outcome.as_ref().err().map(Failure::message);
    if let Some(message) = &error {
        tracing::info!(mirror = id, project, error = %message, "mirror run failed");
    }
    if let Err(e) = db::finish(pool, id, run, error.is_none(), error.as_deref()).await {
        tracing::warn!(error = %e, mirror = id, "mirror result not recorded");
    }
}

async fn attempt(
    pool: &PgPool,
    client: &SafeClient,
    m: &db::Claimed,
) -> std::result::Result<(), Failure> {
    let write = bigit_db::git::access(pool, m.created_by, m.project_id, true)
        .await
        .map_err(|_| Failure::Internal)?;
    if write.is_none() {
        return Err(Failure::Access);
    }
    let credentials = match (&m.credentials_enc, m.auth_method.as_str()) {
        (Some(sealed), "password") => {
            let key = crate::identity::master()
                .await
                .map_err(|_| Failure::Internal)?;
            Some(unseal(key, "mirrors", m.id, sealed).ok_or(Failure::Internal)?)
        }
        (None, "none") => None,
        _ => return Err(Failure::Internal),
    };
    let remote = remote(client, &m.url, credentials.as_ref())
        .await
        .map_err(Failure::Remote)?;
    let rules = if m.only_protected_branches {
        bigit_db::git::rules(pool, m.project_id, 0, None)
            .await
            .map_err(|_| Failure::Internal)?
    } else {
        Vec::new()
    };
    let protected = Protected {
        only: m.only_protected_branches,
        rules: rules
            .into_iter()
            .map(|r| (r.kind == "tag", r.pattern))
            .collect(),
    };
    let project = m.project_id;
    if m.direction == "push" {
        let keep = m.keep_divergent_refs;
        let rejected = crate::refs::storage::run(move || {
            let repo = crate::refs::storage::root(project)?;
            Ok(push(&remote, &repo, &protected, keep))
        })
        .await
        .map_err(|_| Failure::Internal)?
        .map_err(Failure::Remote)?;
        return if rejected.is_empty() {
            Ok(())
        } else {
            Err(Failure::Diverged(rejected))
        };
    }
    let (id, overwrite) = (m.id, m.overwrite_diverged_branches);
    let default_branch = write.map(|p| p.default_branch).unwrap_or_default();
    let pulled = crate::refs::storage::run(move || {
        let repo = crate::refs::storage::root(project)?;
        Ok(pull(
            &remote,
            &repo,
            id,
            &protected,
            overwrite,
            &default_branch,
        ))
    })
    .await
    .map_err(|_| Failure::Internal)??;
    record(
        pool,
        project,
        m.created_by,
        pulled.updates,
        m.trigger_builds,
    )
    .await;
    if pulled.diverged.is_empty() {
        Ok(())
    } else {
        Err(Failure::Diverged(pulled.diverged))
    }
}

pub(crate) struct Protected {
    only: bool,
    /// (is a tag rule, pattern).
    rules: Vec<(bool, String)>,
}

impl Protected {
    fn allows(&self, full: &str) -> bool {
        if !self.only {
            return true;
        }
        let (tag, name) = match bigit_core::refs::parse(full) {
            Some(("branch", name)) => (false, name),
            Some((_, name)) => (true, name),
            None => return false,
        };
        self.rules
            .iter()
            .any(|(is_tag, pattern)| *is_tag == tag && bigit_core::refs::matches(pattern, name))
    }
}

fn push(
    remote: &Remote,
    repo: &FsPath,
    protected: &Protected,
    keep_divergent: bool,
) -> std::result::Result<Vec<String>, RemoteError> {
    let force = if keep_divergent { "" } else { "+" };
    let specs: Vec<String> = if protected.only {
        let mut specs = Vec::new();
        for prefix in ["refs/heads/", "refs/tags/"] {
            for (name, _) in remote::refs(repo, prefix).map_err(|_| RemoteError::Storage)? {
                if protected.allows(&name) && specs.len() < 1000 {
                    specs.push(format!("{force}{name}:{name}"));
                }
            }
        }
        specs
    } else {
        vec![
            format!("{force}refs/heads/*:refs/heads/*"),
            format!("{force}refs/tags/*:refs/tags/*"),
        ]
    };
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    // Pruning deletes remote refs missing here: only for a full, forced mirror.
    let prune = !keep_divergent && !protected.only;
    remote.push(repo, &specs, prune, git_limits())
}

pub(crate) struct Pulled {
    pub(crate) updates: Vec<RefUpdate>,
    pub(crate) diverged: Vec<String>,
}

/// Fetches into a private namespace, then moves the local refs in one atomic update.
fn pull(
    remote: &Remote,
    repo: &FsPath,
    id: i64,
    protected: &Protected,
    overwrite: bool,
    default_branch: &str,
) -> std::result::Result<Pulled, Failure> {
    let staging = format!("refs/bigit-mirror/{id}/");
    let specs = vec![
        format!("+refs/heads/*:{staging}heads/*"),
        format!("+refs/tags/*:{staging}tags/*"),
    ];
    let fetched = remote.fetch(repo, &specs, git_limits());
    let staged = remote::refs(repo, &staging).map_err(|_| Failure::Internal);
    // The staging refs never outlive the run (clients must not see them).
    let cleanup = |rows: &[(String, String)]| {
        let changes: Vec<RefChange> = rows
            .iter()
            .map(|(name, oid)| RefChange {
                name: name.clone(),
                old: oid.clone(),
                new: bigit_core::refs::ZERO.into(),
            })
            .collect();
        let _ = remote::update_refs(repo, &changes);
    };
    let staged = match (fetched, staged) {
        (Ok(()), Ok(rows)) => rows,
        (Err(e), rows) => {
            if let Ok(rows) = rows {
                cleanup(&rows);
            }
            return Err(Failure::Remote(e));
        }
        (Ok(()), Err(e)) => return Err(e),
    };
    let result = plan(
        repo,
        &staging,
        &staged,
        protected,
        overwrite,
        default_branch,
    );
    cleanup(&staged);
    let (changes, diverged) = result?;
    remote::update_refs(repo, &changes).map_err(|_| Failure::Internal)?;
    Ok(Pulled {
        updates: changes
            .into_iter()
            .map(|c| RefUpdate {
                ref_name: c.name,
                old_sha: c.old,
                new_sha: c.new,
            })
            .collect(),
        diverged,
    })
}

type Plan = (Vec<RefChange>, Vec<String>);

fn plan(
    repo: &FsPath,
    staging: &str,
    staged: &[(String, String)],
    protected: &Protected,
    overwrite: bool,
    default_branch: &str,
) -> std::result::Result<Plan, Failure> {
    let mut upstream = BTreeMap::new();
    for (name, oid) in staged {
        let Some(rest) = name.strip_prefix(staging) else {
            continue;
        };
        let full = format!("refs/{rest}");
        if bigit_core::refs::parse(&full).is_some() && protected.allows(&full) {
            upstream.insert(full, oid.clone());
        }
    }
    let mut local = BTreeMap::new();
    for prefix in ["refs/heads/", "refs/tags/"] {
        for (name, oid) in remote::refs(repo, prefix).map_err(|_| Failure::Internal)? {
            local.insert(name, oid);
        }
    }
    let mut changes = Vec::new();
    let mut diverged = Vec::new();
    for (name, new) in &upstream {
        match local.get(name) {
            None => changes.push(RefChange {
                name: name.clone(),
                old: bigit_core::refs::ZERO.into(),
                new: new.clone(),
            }),
            Some(old) if old == new => {}
            Some(old) => {
                let fast_forward = name.starts_with("refs/heads/")
                    && remote::is_ancestor(repo, old, new).map_err(|_| Failure::Internal)?;
                if fast_forward || overwrite {
                    changes.push(RefChange {
                        name: name.clone(),
                        old: old.clone(),
                        new: new.clone(),
                    });
                } else {
                    diverged.push(name.clone());
                }
            }
        }
    }
    if overwrite {
        let default = format!("refs/heads/{default_branch}");
        for (name, old) in &local {
            if !upstream.contains_key(name) && protected.allows(name) && *name != default {
                changes.push(RefChange {
                    name: name.clone(),
                    old: old.clone(),
                    new: bigit_core::refs::ZERO.into(),
                });
            }
        }
    }
    Ok((changes, diverged))
}

/// The bookkeeping of a push for refs moved by the server (pull mirrors, imports), in
/// chunks of the hook's limit. Pipelines run only when `pipelines`.
pub(crate) async fn record(
    pool: &PgPool,
    project: i64,
    user: i64,
    updates: Vec<RefUpdate>,
    pipelines: bool,
) {
    let mut updates = updates;
    while !updates.is_empty() {
        let rest = updates.split_off(updates.len().min(1024));
        let input = HookInput {
            project_id: project,
            user_id: user,
            updates,
            push_options: Vec::new(),
        };
        if !crate::refs::mirrored(pool, &input, pipelines).await {
            tracing::warn!(project, "mirrored refs not recorded");
        }
        updates = rest;
    }
}

#[cfg(test)]
pub(crate) mod tests;

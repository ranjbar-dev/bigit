//! Project import (REPO-7): a repository by URL (any Git host over HTTPS, including
//! GitHub), and from GitLab also labels, milestones, issues and merge requests through
//! its REST API (v4).
//!
//! Users who may create projects in the namespace can import (rate limited, at most a few
//! imports running per user). The project is created at once with an empty repository and
//! the import is queued in the same transaction; a server task runs it in stages
//! (`repository`, `labels`, `milestones`, `issues`, `merge_requests`). Every created
//! entity is recorded with its source id in the same transaction, so a crashed or retried
//! import resumes where it stopped without duplicates. Credentials are sealed per import,
//! used only by the task and deleted when the import ends. Outbound HTTP goes through
//! `SafeClient`, Git through the pinned, redirect-free `bigit_git::remote`.
use crate::mirrors::{Secret, checked_url, credentials, remote, unseal};
use crate::namespaces::{Authorized, Bucket, NewProject, new_project};
use axum::{Json, Router, extract::Path, http::StatusCode as Status};
use bigit_core::net::SafeClient;
use bigit_db::{PgPool, imports as db};
use bigit_git::remote::{self as git, Credentials, RemoteError};
use bigit_server::remotes as api;
use serde_json::{Map, Value};
use std::time::Duration;

mod gitlab;
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, Status>;
const BAD: Status = Status::BAD_REQUEST;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;
/// Imports of one user that may run (or wait) at the same time.
const MAX_RUNNING: i64 = 3;
const LEASE: i32 = 900;
const MAX_ATTEMPTS: i32 = 5;

fn internal<E: std::fmt::Display>(e: E) -> Status {
    tracing::error!(error = %e, "import request failed");
    ERROR
}

pub fn register(mut app: Router) -> Router {
    app = api::import_project(app, import);
    api::import_status(app, status)
}

/// A validated import, ready to queue with its project.
pub(crate) struct Request {
    source: &'static str,
    url: String,
    source_project: Option<String>,
    secret: Option<Secret>,
}

/// A GitLab project path (`group/sub/project`) or numeric id.
fn source_project(raw: &str) -> Option<String> {
    let valid = !raw.is_empty()
        && raw.len() <= 512
        && raw.split('/').count() <= 20
        && raw.split('/').all(|s| {
            !s.is_empty()
                && !s.starts_with('.')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        });
    valid.then(|| raw.to_owned())
}

/// Checks the caller's limits and the source; nothing is created yet.
pub(crate) async fn request(
    a: &Authorized,
    source: &str,
    url: &str,
    project: Option<&str>,
    secret: Option<Secret>,
) -> Result<Request> {
    let source: &'static str = match source {
        "url" => "url",
        "github" => "github",
        "gitlab" => "gitlab",
        _ => return Err(BAD),
    };
    let source_project = match (source, project) {
        ("gitlab", Some(p)) => Some(source_project(p).ok_or(BAD)?),
        ("gitlab", None) => return Err(BAD),
        (_, Some(_)) => return Err(BAD),
        (_, None) => None,
    };
    let allow = crate::webhooks::allowlist(&a.pool).await?;
    let url = checked_url(url.trim_end_matches('/'), &allow)?;
    a.limit(Bucket::Import).await?;
    if db::running_for(&a.pool, a.viewer).await.map_err(internal)? >= MAX_RUNNING {
        return Err(Status::TOO_MANY_REQUESTS);
    }
    Ok(Request {
        source,
        url: url.trim_end_matches('/').to_owned(),
        source_project,
        secret,
    })
}

/// Queues the import of a project being created in `tx`.
pub(crate) async fn queue(
    tx: &mut bigit_db::PgConnection,
    actor: i64,
    project: i64,
    request: Request,
) -> Result<i64> {
    let key = crate::identity::master().await?;
    let sealer = |row: i64| match &request.secret {
        Some(s) => crate::mirrors::seal(key, "imports", row, s).map(Some),
        None => Ok(None),
    };
    db::create(
        tx,
        project,
        actor,
        &db::NewImport {
            source: request.source,
            source_url: &request.url,
            source_project: request.source_project.as_deref(),
        },
        &sealer,
    )
    .await
    .map_err(internal)
}

fn view(s: db::Status) -> api::ImportStatus {
    api::ImportStatus {
        project_id: s.project_id,
        import_source: s.source,
        import_url: s.source_url,
        source_project: s.source_project,
        import_status: s.status,
        import_stage: s.stage,
        import_error: s.error,
        stats: s.stats,
        created_at: s.created_at,
        started_at: s.started_at,
        finished_at: s.finished_at,
    }
}

async fn import(
    a: Authorized,
    Json(input): Json<api::ImportProject>,
) -> Result<Json<api::ImportedProject>> {
    let secret = credentials(input.username.as_deref(), input.password.as_deref())?;
    let request = request(
        &a,
        &input.source,
        &input.url,
        input.source_project.as_deref(),
        secret,
    )
    .await?;
    let (project, _) = new_project(
        &a,
        NewProject {
            name: input.name,
            path: input.path,
            namespace_id: input.namespace_id,
            visibility: input.visibility,
            readme: false,
            gitignore: None,
            license: None,
        },
        Some(request),
    )
    .await?;
    let status = db::status(&a.pool, project.id)
        .await
        .map_err(internal)?
        .ok_or(ERROR)?;
    Ok(Json(api::ImportedProject {
        project,
        import: view(status),
    }))
}

async fn status(a: Authorized, Path(id): Path<String>) -> Result<Json<api::ImportStatus>> {
    let project = a.repository(&id, 20).await?;
    let status = db::status(&a.pool, project.id)
        .await
        .map_err(internal)?
        .ok_or(Status::NOT_FOUND)?;
    Ok(Json(view(status)))
}

/// Runs queued imports until shutdown, two at a time.
pub(crate) fn spawn(pool: PgPool) {
    for _ in 0..2 {
        let pool = pool.clone();
        tokio::spawn(async move {
            loop {
                let client = match crate::mirrors::client(&pool).await {
                    Ok(client) => client,
                    Err(e) => {
                        tracing::warn!(error = %e, "import runner idle");
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        continue;
                    }
                };
                match db::claim(&pool, LEASE).await {
                    Ok(Some(claimed)) => execute(&pool, &client, claimed).await,
                    Ok(None) => tokio::time::sleep(Duration::from_secs(5)).await,
                    Err(e) => {
                        tracing::warn!(error = %e, "import claim failed");
                        tokio::time::sleep(Duration::from_secs(30)).await;
                    }
                }
            }
        });
    }
}

/// Claims and runs one queued import (tests). Returns the import id.
#[cfg(test)]
pub(crate) async fn run_once(pool: &PgPool, client: &SafeClient) -> Option<i64> {
    let claimed = db::claim(pool, LEASE).await.ok()??;
    let id = claimed.id;
    execute(pool, client, claimed).await;
    Some(id)
}

/// Why a run stopped.
pub(crate) enum Stop {
    /// Will not succeed on retry (fixed message).
    Fatal(&'static str),
    /// May succeed later (fixed message).
    Transient(&'static str),
    /// The lease was lost: another runner owns the import now.
    Lost,
}

impl From<RemoteError> for Stop {
    fn from(e: RemoteError) -> Self {
        let message = match e {
            RemoteError::Invalid => "the source URL is not allowed",
            RemoteError::Auth => "authentication with the source failed",
            RemoteError::NotFound => "the source repository was not found",
            RemoteError::Redirect => "the source answered with a redirect, which is not followed",
            RemoteError::Connect => "could not connect to the source",
            RemoteError::Tls => "TLS verification with the source failed",
            RemoteError::Timeout => "the source timed out",
            RemoteError::TooLarge => "the source repository exceeds the size limit",
            RemoteError::Rejected | RemoteError::Failed => "fetching the repository failed",
            RemoteError::Storage => "the repository could not be written",
            RemoteError::GitTooOld => {
                "the server's Git is too old for remote operations (2.37 or newer is required)"
            }
        };
        match e {
            RemoteError::Connect
            | RemoteError::Timeout
            | RemoteError::Failed
            | RemoteError::Storage => Stop::Transient(message),
            _ => Stop::Fatal(message),
        }
    }
}

/// The state of one run, handed to the stages.
pub(crate) struct Run<'a> {
    pub(crate) pool: &'a PgPool,
    pub(crate) client: &'a SafeClient,
    pub(crate) import: &'a db::Claimed,
    pub(crate) credentials: Option<Credentials>,
    pub(crate) stats: Map<String, Value>,
    pub(crate) stage: &'static str,
    since_progress: usize,
}

impl Run<'_> {
    pub(crate) fn count(&mut self, key: &str, n: i64) {
        let current = self.stats.get(key).and_then(Value::as_i64).unwrap_or(0);
        self.stats.insert(key.to_owned(), Value::from(current + n));
    }

    /// Stores progress (and extends the lease) every few entities.
    pub(crate) async fn tick(&mut self) -> std::result::Result<(), Stop> {
        self.since_progress += 1;
        if self.since_progress >= 25 {
            self.save().await?;
        }
        Ok(())
    }

    pub(crate) async fn save(&mut self) -> std::result::Result<(), Stop> {
        self.since_progress = 0;
        let stats = Value::Object(self.stats.clone());
        match db::progress(
            self.pool,
            self.import.id,
            self.import.run,
            self.stage,
            &stats,
            LEASE,
        )
        .await
        {
            Ok(true) => Ok(()),
            Ok(false) => Err(Stop::Lost),
            Err(_) => Err(Stop::Transient("the import state could not be saved")),
        }
    }

    pub(crate) async fn enter(&mut self, stage: &'static str) -> std::result::Result<(), Stop> {
        self.stage = stage;
        self.save().await
    }
}

const STAGES: [&str; 6] = [
    "repository",
    "labels",
    "milestones",
    "issues",
    "merge_requests",
    "done",
];

async fn execute(pool: &PgPool, client: &SafeClient, import: db::Claimed) {
    let stats = match &import.stats {
        Value::Object(map) => map.clone(),
        _ => Map::new(),
    };
    let mut run = Run {
        pool,
        client,
        import: &import,
        credentials: None,
        stats,
        stage: "repository",
        since_progress: 0,
    };
    let result = attempt(&mut run).await;
    let stats = Value::Object(run.stats.clone());
    let outcome = match &result {
        Ok(()) => db::Outcome::Finished,
        Err(Stop::Lost) => return,
        Err(Stop::Fatal(message)) => db::Outcome::Failed(message),
        Err(Stop::Transient(message)) if import.attempts < MAX_ATTEMPTS => {
            db::Outcome::Retry(message, 60 << import.attempts.clamp(0, 6))
        }
        Err(Stop::Transient(message)) => db::Outcome::Failed(message),
    };
    if let db::Outcome::Failed(message) | db::Outcome::Retry(message, _) = outcome {
        tracing::info!(
            import = import.id,
            project = import.project_id,
            error = message,
            "import stopped"
        );
    }
    if let Err(e) = db::finish(pool, import.id, import.run, outcome, &stats).await {
        tracing::warn!(error = %e, import = import.id, "import result not recorded");
    }
}

async fn attempt(run: &mut Run<'_>) -> std::result::Result<(), Stop> {
    let import = run.import;
    if bigit_db::git::access(run.pool, import.created_by, import.project_id, true)
        .await
        .map_err(|_| Stop::Transient("the project could not be read"))?
        .is_none()
    {
        return Err(Stop::Fatal(
            "the importing user can no longer write to the project",
        ));
    }
    run.credentials = match &import.credentials_enc {
        Some(sealed) => {
            let key = crate::identity::master()
                .await
                .map_err(|_| Stop::Transient("credentials are unavailable"))?;
            Some(
                unseal(key, "imports", import.id, sealed)
                    .ok_or(Stop::Fatal("the stored credentials are unreadable"))?,
            )
        }
        None => None,
    };
    let start = STAGES.iter().position(|s| *s == import.stage).unwrap_or(0);
    let gitlab = import.source == "gitlab";
    for stage in &STAGES[start..] {
        match *stage {
            "repository" => {
                run.enter("repository").await?;
                if gitlab {
                    gitlab::repository(run).await?;
                } else {
                    let url = import.source_url.clone();
                    repository(run, &url, false).await?;
                }
            }
            "done" => {}
            _ if !gitlab => {}
            "labels" => {
                run.enter("labels").await?;
                gitlab::labels(run).await?;
            }
            "milestones" => {
                run.enter("milestones").await?;
                gitlab::milestones(run).await?;
            }
            "issues" => {
                run.enter("issues").await?;
                gitlab::issues(run).await?;
            }
            "merge_requests" => {
                run.enter("merge_requests").await?;
                gitlab::merge_requests(run).await?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Clones branches and tags (and GitLab merge request heads) into the new repository,
/// then sets the default branch.
pub(crate) async fn repository(
    run: &mut Run<'_>,
    url: &str,
    merge_requests: bool,
) -> std::result::Result<(), Stop> {
    let remote = remote(run.client, url, run.credentials.as_ref()).await?;
    let project = run.import.project_id;
    let (default, heads) = crate::refs::storage::run(move || {
        let repo = crate::refs::storage::root(project)?;
        let mut specs = vec![
            "+refs/heads/*:refs/heads/*".to_owned(),
            "+refs/tags/*:refs/tags/*".to_owned(),
        ];
        if merge_requests {
            specs.push("+refs/merge-requests/*/head:refs/merge-requests/*/head".to_owned());
        }
        let limits = crate::mirrors::git_limits();
        let fetched = remote
            .fetch(&repo, &specs, limits)
            .and_then(|()| remote.default_branch(&repo, limits));
        let heads = git::refs(&repo, "refs/heads/").unwrap_or_default();
        Ok((fetched, heads))
    })
    .await
    .map_err(|_| Stop::Transient("the repository could not be written"))?;
    let default = default?;
    let branch = default
        .filter(|b| {
            heads
                .iter()
                .any(|(name, _)| *name == format!("refs/heads/{b}"))
        })
        .or_else(|| {
            heads
                .first()
                .and_then(|(name, _)| name.strip_prefix("refs/heads/").map(str::to_owned))
        });
    run.count("branches", heads.len() as i64);
    if let Some(branch) = branch {
        let head = branch.clone();
        crate::refs::storage::run(move || {
            let repo = crate::refs::storage::root(project)?;
            git::set_head(&repo, &head).map_err(|_| ERROR)
        })
        .await
        .map_err(|_| Stop::Transient("the repository could not be written"))?;
        db::set_default_branch(run.pool, project, &branch)
            .await
            .map_err(|_| Stop::Transient("the project could not be updated"))?;
        // Code search indexes the default branch.
        if let Some((name, oid)) = heads
            .iter()
            .find(|(name, _)| *name == format!("refs/heads/{branch}"))
        {
            let input = bigit_server::repository::HookInput {
                project_id: project,
                user_id: run.import.created_by,
                updates: vec![bigit_server::repository::RefUpdate {
                    ref_name: name.clone(),
                    old_sha: bigit_core::refs::ZERO.into(),
                    new_sha: oid.clone(),
                }],
                push_options: Vec::new(),
            };
            crate::search::pushed(run.pool, &input).await;
        }
    }
    Ok(())
}

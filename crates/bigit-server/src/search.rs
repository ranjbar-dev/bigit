//! Search (SRCH-1, SRCH-2): `GET /api/v1/search` and the indexer.
//!
//! The indexes (`bigit_search::Engine`) live under `BIGIT__SEARCH_ROOT` (default
//! `search/` in the storage volume) and are written only by this process: one writer per index, fed by the
//! `search_queue` table that database triggers fill (projects, issues, merge requests,
//! users, namespaces) and that pushes to a default branch fill for code. The queue is a
//! set (one row per document, with a sequence number), so a burst of changes collapses to
//! one rewrite, and a row is removed only after the index commit that covered it.
//!
//! Every query is filtered in the index by the viewer's memberships and then re-checked
//! against Postgres for the returned page (`issue_visible`, `mr_visible`,
//! `effective_level`), so a stale index can miss results but never leak them.
use crate::namespaces::{Authorized, Bucket};
use axum::{Extension, Json, Router, extract::Query, http::StatusCode as Status};
use bigit_db::{PgPool, search as db};
use bigit_search::{Access, CodeDoc, Engine, EntityDoc, Kind, Page, Scope, Viewer, files, query};
use bigit_server::integrations as api;
use serde::Deserialize;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::Arc;
use std::time::Duration;

type Result<T> = std::result::Result<T, Status>;
const BAD: Status = Status::BAD_REQUEST;
const HIDDEN: Status = Status::NOT_FOUND;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;
const UNAVAILABLE: Status = Status::SERVICE_UNAVAILABLE;
/// Memberships read per query (more only hide results; the page is re-checked anyway).
const GRANTS_CAP: i64 = 5000;
/// Queue rows per index commit.
const BATCH: i64 = 200;

fn internal<E: std::fmt::Display>(e: E) -> Status {
    tracing::error!(error = %e, "search failed");
    ERROR
}

/// The search engine shared by the handler and the indexer.
#[derive(Clone)]
pub(crate) struct SearchIndex(pub(crate) Arc<Engine>);

pub fn register(app: Router) -> Router {
    api::search(app, search)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    scope: String,
    search: String,
    project_id: Option<String>,
    group_id: Option<String>,
    page: Option<i64>,
    per_page: Option<i64>,
}

fn web() -> String {
    bigit_mail::origin()
}

fn u(ids: &[i64]) -> Vec<u64> {
    ids.iter().filter_map(|i| u64::try_from(*i).ok()).collect()
}

fn i(id: u64) -> i64 {
    i64::try_from(id).unwrap_or(i64::MAX)
}

/// Results in the order the index ranked them, keeping only rows Postgres allowed.
fn ordered<T>(ids: &[u64], rows: Vec<T>, id: impl Fn(&T) -> i64) -> Vec<T> {
    let mut by_id: HashMap<i64, T> = rows.into_iter().map(|r| (id(&r), r)).collect();
    ids.iter().filter_map(|x| by_id.remove(&i(*x))).collect()
}

async fn search(
    a: Authorized,
    index: Option<Extension<SearchIndex>>,
    Query(p): Query<Params>,
) -> Result<Json<api::SearchResults>> {
    let scope = match p.scope.as_str() {
        "projects" => "projects",
        "issues" => "issues",
        "merge_requests" => "merge_requests",
        "users" => "users",
        "blobs" | "code" => "blobs",
        _ => return Err(BAD),
    };
    let q = query::parse(&p.search, scope == "blobs").map_err(|_| BAD)?;
    let per_page = p.per_page.unwrap_or(20);
    let page = p.page.unwrap_or(1);
    if !(1..=100).contains(&per_page) || page < 1 {
        return Err(BAD);
    }
    let offset = usize::try_from((page - 1).saturating_mul(per_page)).map_err(|_| BAD)?;
    let limit = usize::try_from(per_page).map_err(|_| BAD)?;
    if offset + limit > bigit_search::MAX_OFFSET {
        return Err(BAD);
    }
    a.limit(Bucket::Search).await?;
    let mut filter = Scope::default();
    if let Some(id) = &p.project_id {
        let key = crate::namespaces::lookup(id)?;
        let project = bigit_db::namespaces::project(&a.pool, a.viewer, key)
            .await
            .map_err(internal)?
            .ok_or(HIDDEN)?;
        if a.project_ids()
            .is_some_and(|ids| !ids.contains(&project.id))
        {
            return Err(HIDDEN);
        }
        crate::namespaces::readable(&a.pool, a.viewer, "project", project.id).await?;
        filter.project_id = u64::try_from(project.id).ok();
    }
    if let Some(id) = &p.group_id {
        let key = crate::namespaces::lookup(id)?;
        let group = bigit_db::namespaces::group(&a.pool, a.viewer, key)
            .await
            .map_err(internal)?
            .ok_or(HIDDEN)?;
        // Limited viewers may scope a search to the group; results are filtered by the
        // viewer's own access as everywhere else.
        if !bigit_core::policy::GroupView::of(group.level, group.limited).can_read() {
            return Err(HIDDEN);
        }
        filter.namespace_id = u64::try_from(group.namespace_id).ok();
    }
    let Some(Extension(SearchIndex(engine))) = index else {
        return Err(UNAVAILABLE);
    };
    let g = db::grants(&a.pool, a.viewer, GRANTS_CAP)
        .await
        .map_err(internal)?;
    let viewer = Viewer {
        user_id: u64::try_from(a.viewer).unwrap_or_default(),
        allowed_projects: a.project_ids().map(u),
        guest_namespaces: u(&g.guest_namespaces),
        guest_projects: u(&g.guest_projects),
        reporter_namespaces: u(&g.reporter_namespaces),
        reporter_projects: u(&g.reporter_projects),
    };
    let window = Page { offset, limit };
    let mut out = api::SearchResults {
        scope: scope.into(),
        projects: Vec::new(),
        issues: Vec::new(),
        merge_requests: Vec::new(),
        users: Vec::new(),
        blobs: Vec::new(),
        page,
        per_page,
        next_page: None,
    };
    let web = web();
    let more = if scope == "blobs" {
        let hits =
            tokio::task::spawn_blocking(move || engine.search_code(&q, &viewer, filter, &window))
                .await
                .map_err(internal)?
                .map_err(internal)?;
        let ids: Vec<i64> = hits.items.iter().map(|h| i(h.project_id)).collect();
        let allowed: HashMap<i64, db::CodeAccess> = db::readable_code(&a.pool, a.viewer, &ids)
            .await
            .map_err(internal)?
            .into_iter()
            .map(|c| (c.id, c))
            .collect();
        for h in hits.items {
            let Some(p) = allowed.get(&i(h.project_id)) else {
                continue;
            };
            out.blobs.push(api::SearchBlob {
                project_id: p.id,
                project_path: p.full_path.clone(),
                filename: h.path.rsplit('/').next().unwrap_or_default().to_owned(),
                web_url: format!(
                    "{web}/{}/-/blob/{}/{}",
                    p.full_path, p.default_branch, h.path
                ),
                path: h.path,
                ref_name: p.default_branch.clone(),
                blob_id: h.blob,
                startline: h.lines.first().map_or(1, |l| l.number),
                lines: h
                    .lines
                    .into_iter()
                    .map(|l| api::SearchLine {
                        number: l.number,
                        text: l.text,
                        highlights: l.highlights,
                    })
                    .collect(),
            });
        }
        hits.more
    } else {
        let kind = match scope {
            "projects" => Kind::Project,
            "issues" => Kind::Issue,
            "merge_requests" => Kind::MergeRequest,
            _ => Kind::User,
        };
        let hits = tokio::task::spawn_blocking(move || {
            engine.search_entities(kind, &q, &viewer, filter, &window)
        })
        .await
        .map_err(internal)?
        .map_err(internal)?;
        let ids: Vec<i64> = hits.items.iter().map(|x| i(*x)).collect();
        match kind {
            Kind::Project => {
                let rows = db::visible_projects(&a.pool, a.viewer, &ids)
                    .await
                    .map_err(internal)?;
                out.projects = ordered(&hits.items, rows, |r| r.id)
                    .into_iter()
                    .map(|r| api::SearchProject {
                        web_url: format!("{web}/{}", r.full_path),
                        id: r.id,
                        name: r.name,
                        path: r.path,
                        path_with_namespace: r.full_path,
                        description: r.description,
                        visibility: r.visibility,
                        default_branch: r.default_branch,
                        archived: r.archived,
                    })
                    .collect();
            }
            Kind::Issue => {
                let rows = db::visible_issues(&a.pool, a.viewer, &ids)
                    .await
                    .map_err(internal)?;
                out.issues = ordered(&hits.items, rows, |r| r.id)
                    .into_iter()
                    .filter(|r| {
                        a.project_ids()
                            .is_none_or(|ids| ids.contains(&r.project_id))
                    })
                    .map(|r| api::SearchIssue {
                        web_url: format!("{web}/{}/-/issues/{}", r.project_path, r.iid),
                        id: r.id,
                        iid: r.iid,
                        project_id: r.project_id,
                        project_path: r.project_path,
                        title: r.title,
                        state: r.state,
                        confidential: r.confidential,
                        author: api::SearchAuthor {
                            id: r.author_id,
                            username: r.author_username,
                            name: r.author_name,
                            avatar_path: r.author_avatar_path,
                        },
                        created_at: r.created_at,
                        updated_at: r.updated_at,
                    })
                    .collect();
            }
            Kind::MergeRequest => {
                let rows = db::visible_mrs(&a.pool, a.viewer, &ids)
                    .await
                    .map_err(internal)?;
                out.merge_requests = ordered(&hits.items, rows, |r| r.id)
                    .into_iter()
                    .filter(|r| {
                        a.project_ids()
                            .is_none_or(|ids| ids.contains(&r.project_id))
                    })
                    .map(|r| api::SearchMergeRequest {
                        web_url: format!("{web}/{}/-/merge_requests/{}", r.project_path, r.iid),
                        id: r.id,
                        iid: r.iid,
                        project_id: r.project_id,
                        project_path: r.project_path,
                        title: r.title,
                        state: r.state,
                        draft: r.draft,
                        source_branch: r.source_branch,
                        target_branch: r.target_branch,
                        author: api::SearchAuthor {
                            id: r.author_id,
                            username: r.author_username,
                            name: r.author_name,
                            avatar_path: r.author_avatar_path,
                        },
                        created_at: r.created_at,
                        updated_at: r.updated_at,
                    })
                    .collect();
            }
            Kind::User => {
                let rows = db::visible_users(&a.pool, &ids).await.map_err(internal)?;
                out.users = ordered(&hits.items, rows, |r| r.id)
                    .into_iter()
                    .map(|r| api::SearchUser {
                        web_url: format!("{web}/{}", r.username),
                        avatar_path: r.has_avatar.then(|| format!("/-/avatars/{}", r.id)),
                        id: r.id,
                        username: r.username,
                        name: r.name,
                    })
                    .collect();
            }
        }
        hits.more
    };
    if more && offset + 2 * limit <= bigit_search::MAX_OFFSET {
        out.next_page = Some(page + 1);
    }
    Ok(Json(out))
}

// ---------------------------------------------------------------------------------------
// Indexing.

/// The index directory: `BIGIT__SEARCH_ROOT`, by default `search/` in the storage volume
/// (writable by the unprivileged server user; the index is rebuilt from Postgres if lost).
fn root() -> std::path::PathBuf {
    std::env::var_os("BIGIT__SEARCH_ROOT")
        .map(Into::into)
        .unwrap_or_else(|| crate::uploads::root().join("search"))
}

/// Opens the indexes; a new or version-bumped index queues a full rebuild.
pub(crate) async fn open(pool: &PgPool) -> anyhow::Result<SearchIndex> {
    open_at(pool, root()).await
}

pub(crate) async fn open_at(pool: &PgPool, dir: std::path::PathBuf) -> anyhow::Result<SearchIndex> {
    let (engine, fresh) = tokio::task::spawn_blocking(move || Engine::open(&dir)).await??;
    if fresh {
        let mut conn = pool.acquire().await?;
        db::enqueue(&mut conn, "all", 0).await?;
    }
    Ok(SearchIndex(Arc::new(engine)))
}

/// Runs the indexer until the process ends.
pub(crate) fn spawn(pool: PgPool, index: SearchIndex) {
    tokio::spawn(async move {
        loop {
            match drain(&pool, &index).await {
                Ok(0) => tokio::time::sleep(Duration::from_secs(2)).await,
                Ok(_) => {}
                Err(status) => {
                    tracing::warn!(status = status.as_u16(), "search indexing failed");
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            }
        }
    });
}

/// Indexes one batch of the queue; returns how many rows it took (0: idle).
pub(crate) async fn drain(pool: &PgPool, index: &SearchIndex) -> Result<usize> {
    let batch = db::next_batch(pool, BATCH).await.map_err(internal)?;
    if batch.is_empty() {
        return Ok(0);
    }
    let engine = index.0.clone();
    let mut code_states = Vec::new();
    let mut result = Ok(());
    for item in &batch {
        if let Err(status) = apply(pool, &engine, item, &mut code_states).await {
            result = Err(status);
            break;
        }
    }
    let engine2 = engine.clone();
    if result.is_err() {
        // Nothing of a failed batch is kept; the rows stay queued.
        let _ = tokio::task::spawn_blocking(move || engine2.rollback()).await;
        return result.map(|_| 0);
    }
    tokio::task::spawn_blocking(move || engine2.commit())
        .await
        .map_err(internal)?
        .map_err(internal)?;
    for (project, sha, bytes) in code_states {
        let files = {
            let engine = engine.clone();
            tokio::task::spawn_blocking(move || {
                engine.code_files(u64::try_from(project).unwrap_or_default())
            })
            .await
            .map_err(internal)?
            .map_err(internal)?
        };
        match sha {
            Some(sha) => db::set_code_state(
                pool,
                project,
                Some(&sha),
                i32::try_from(files).unwrap_or(i32::MAX),
                bytes,
            )
            .await
            .map_err(internal)?,
            None => db::clear_code_state(pool, project)
                .await
                .map_err(internal)?,
        }
    }
    let ids: Vec<i64> = batch.iter().map(|b| b.id).collect();
    let seqs: Vec<i64> = batch.iter().map(|b| b.seq).collect();
    db::done(pool, &ids, &seqs).await.map_err(internal)?;
    Ok(batch.len())
}

fn access(project: i64, internal: bool, namespaces: &[i64]) -> Access {
    Access {
        project_id: u64::try_from(project).unwrap_or_default(),
        internal,
        namespaces: u(namespaces),
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> bigit_search::Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(internal)?
        .map_err(internal)
}

/// `(project, indexed sha or None when the project has no code, bytes)`.
type CodeState = (i64, Option<String>, i64);

async fn apply(
    pool: &PgPool,
    engine: &Arc<Engine>,
    item: &db::QueueItem,
    code_states: &mut Vec<CodeState>,
) -> Result<()> {
    let e = engine.clone();
    let id = item.target_id;
    let uid = u64::try_from(id).unwrap_or_default();
    match item.kind.as_str() {
        "all" => {
            blocking(move || {
                e.clear()?;
                e.commit()
            })
            .await?;
            db::enqueue_everything(pool).await.map_err(internal)?;
        }
        "project" | "project_acl" => {
            if item.kind == "project_acl" {
                db::enqueue_project_children(pool, id)
                    .await
                    .map_err(internal)?;
            }
            match db::project_doc(pool, id).await.map_err(internal)? {
                Some(p) => {
                    let doc = EntityDoc {
                        kind: Kind::Project,
                        id: uid,
                        access: Some(access(p.id, p.internal, &p.namespaces)),
                        title: format!("{} {} {}", p.name, p.path, p.full_path),
                        body: p.description,
                        confidential: false,
                        author: 0,
                        assignees: Vec::new(),
                        open: true,
                    };
                    blocking(move || e.put_entity(&doc)).await?;
                }
                None => {
                    blocking(move || {
                        e.delete_entity(Kind::Project, uid)?;
                        e.delete_project_entities(uid)?;
                        e.delete_project_code(uid)
                    })
                    .await?;
                    code_states.push((id, None, 0));
                }
            }
        }
        "namespace" | "namespace_acl" => {
            db::enqueue_namespace_projects(pool, id, item.kind == "namespace_acl")
                .await
                .map_err(internal)?;
        }
        "issue" => match db::issue_doc(pool, id).await.map_err(internal)? {
            Some(d) => {
                let doc = EntityDoc {
                    kind: Kind::Issue,
                    id: uid,
                    access: Some(access(d.project_id, d.internal, &d.namespaces)),
                    title: d.title,
                    body: d.description,
                    confidential: d.confidential,
                    author: u64::try_from(d.author_id).unwrap_or_default(),
                    assignees: u(&d.assignees),
                    open: d.state == "opened",
                };
                blocking(move || e.put_entity(&doc)).await?;
            }
            None => blocking(move || e.delete_entity(Kind::Issue, uid)).await?,
        },
        "mr" => match db::mr_doc(pool, id).await.map_err(internal)? {
            Some(d) => {
                let doc = EntityDoc {
                    kind: Kind::MergeRequest,
                    id: uid,
                    access: Some(access(d.project_id, d.internal, &d.namespaces)),
                    title: d.title,
                    body: format!("{}\n{} {}", d.description, d.source_branch, d.target_branch),
                    confidential: false,
                    author: u64::try_from(d.author_id).unwrap_or_default(),
                    assignees: Vec::new(),
                    open: d.state == "opened",
                };
                blocking(move || e.put_entity(&doc)).await?;
            }
            None => blocking(move || e.delete_entity(Kind::MergeRequest, uid)).await?,
        },
        "user" => match db::user_doc(pool, id).await.map_err(internal)? {
            Some(d) => {
                let doc = EntityDoc {
                    kind: Kind::User,
                    id: uid,
                    access: None,
                    title: format!("{} {}", d.username, d.name),
                    body: String::new(),
                    confidential: false,
                    author: 0,
                    assignees: Vec::new(),
                    open: true,
                };
                blocking(move || e.put_entity(&doc)).await?;
            }
            None => blocking(move || e.delete_entity(Kind::User, uid)).await?,
        },
        "code" | "code_full" => {
            let Some(p) = db::code_project(pool, id).await.map_err(internal)? else {
                blocking(move || e.delete_project_code(uid)).await?;
                code_states.push((id, None, 0));
                return Ok(());
            };
            let previous = db::code_state(pool, id).await.map_err(internal)?;
            let full = item.kind == "code_full";
            // A repository that cannot be read must not stall the queue: its code stays
            // as indexed before, and the next push or reindex tries again.
            match crate::refs::storage::run(move || {
                index_code(&e, &p, full, previous.map_or(0, |s| s.bytes))
            })
            .await
            {
                Ok(Some(state)) => code_states.push((id, state.0, state.1)),
                Ok(None) => {}
                Err(status) => {
                    tracing::warn!(
                        project = id,
                        status = status.as_u16(),
                        "code indexing failed"
                    )
                }
            }
        }
        other => tracing::warn!(kind = other, "unknown search queue kind"),
    }
    Ok(())
}

/// `git cat-file --batch`, one blob at a time.
struct Blobs {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Blobs {
    fn open(root: &Path) -> Result<Self> {
        let mut child = bigit_git::repo::command(root)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| ERROR)?;
        let input = child.stdin.take().ok_or(ERROR)?;
        let output = BufReader::new(child.stdout.take().ok_or(ERROR)?);
        Ok(Self {
            child,
            input,
            output,
        })
    }

    /// The blob's bytes, or `None` when it is missing or larger than `max`.
    fn read(&mut self, sha: &str, max: u64) -> Result<Option<Vec<u8>>> {
        if !bigit_core::refs::oid(sha) {
            return Ok(None);
        }
        writeln!(self.input, "{sha}").map_err(|_| ERROR)?;
        self.input.flush().map_err(|_| ERROR)?;
        let mut header = String::new();
        self.output.read_line(&mut header).map_err(|_| ERROR)?;
        let mut parts = header.split_ascii_whitespace();
        let (_, kind, size) = (parts.next(), parts.next(), parts.next());
        if kind != Some("blob") {
            return Ok(None);
        }
        let size: u64 = size.and_then(|s| s.parse().ok()).ok_or(ERROR)?;
        if size > max {
            std::io::copy(&mut (&mut self.output).take(size + 1), &mut std::io::sink())
                .map_err(|_| ERROR)?;
            return Ok(None);
        }
        let mut bytes = vec![0; usize::try_from(size).map_err(|_| ERROR)?];
        self.output.read_exact(&mut bytes).map_err(|_| ERROR)?;
        let mut newline = [0u8; 1];
        self.output.read_exact(&mut newline).map_err(|_| ERROR)?;
        Ok(Some(bytes))
    }
}

impl Drop for Blobs {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A file to (re)index: `(path, blob sha)`; `None` blob means delete.
type Change = (String, Option<(String, u64)>);

/// Every file of the tree, by `git ls-tree -r --long`.
fn tree(root: &Path, head: &str) -> Result<Vec<Change>> {
    let out = bigit_git::read::bounded(
        bigit_git::repo::command(root).args(["ls-tree", "-r", "-z", "--long", head]),
        256 * 1024 * 1024,
    )
    .map_err(|_| ERROR)?;
    let mut files = Vec::new();
    for record in out.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let Ok(text) = std::str::from_utf8(record) else {
            continue;
        };
        let Some((meta, path)) = text.split_once('\t') else {
            continue;
        };
        let mut m = meta.split_ascii_whitespace();
        let (mode, kind, sha, size) = (m.next(), m.next(), m.next(), m.next());
        if kind != Some("blob") || mode == Some("120000") {
            continue;
        }
        let (Some(sha), Some(size)) = (sha, size.and_then(|s| s.parse::<u64>().ok())) else {
            continue;
        };
        files.push((path.to_owned(), Some((sha.to_owned(), size))));
    }
    Ok(files)
}

/// What changed between two commits, by `git diff-tree --raw`. `None` when the old commit
/// is gone (force push and gc) and a full index is needed.
fn diff(root: &Path, old: &str, new: &str) -> Result<Option<Vec<Change>>> {
    let Ok(out) = bigit_git::read::bounded(
        bigit_git::repo::command(root).args([
            "diff-tree",
            "-r",
            "-z",
            "--raw",
            "--no-renames",
            old,
            new,
        ]),
        64 * 1024 * 1024,
    ) else {
        return Ok(None);
    };
    let mut changes = Vec::new();
    let mut parts = out.split(|b| *b == 0);
    while let (Some(meta), Some(path)) = (parts.next(), parts.next()) {
        let Ok(meta) = std::str::from_utf8(meta) else {
            continue;
        };
        let Ok(path) = std::str::from_utf8(path) else {
            continue;
        };
        // ":<old mode> <new mode> <old sha> <new sha> <status>"
        let fields: Vec<&str> = meta
            .trim_start_matches(':')
            .split_ascii_whitespace()
            .collect();
        let [_, new_mode, _, new_sha, status] = fields[..] else {
            continue;
        };
        if status.starts_with('D') || new_mode == "120000" || new_mode == "160000" {
            changes.push((path.to_owned(), None));
        } else {
            // The size is read with the blob (oversized blobs are skipped there).
            changes.push((path.to_owned(), Some((new_sha.to_owned(), 0))));
        }
    }
    if changes.len() > files::MAX_FILES {
        return Ok(None);
    }
    Ok(Some(changes))
}

/// Indexes a project's default branch. Returns the new state, or `None` when nothing
/// changed.
fn index_code(
    engine: &Engine,
    p: &db::CodeProject,
    full: bool,
    previous_bytes: i64,
) -> Result<Option<(Option<String>, i64)>> {
    let project = u64::try_from(p.id).unwrap_or_default();
    let root = crate::refs::storage::root(p.id)?;
    let reader = bigit_git::read::Reader::open(&root).map_err(|_| ERROR)?;
    // `resolve` takes a short name and tries the branch first.
    let Ok(head) = reader.resolve(&p.default_branch) else {
        engine.delete_project_code(project).map_err(internal)?;
        return Ok(Some((None, 0)));
    };
    let head = head.to_string();
    if !full && p.indexed_sha.as_deref() == Some(head.as_str()) {
        return Ok(None);
    }
    let incremental = match (&p.indexed_sha, full) {
        (Some(old), false) => diff(&root, old, &head)?,
        _ => None,
    };
    let (changes, mut bytes) = match incremental {
        Some(changes) => (changes, previous_bytes),
        None => {
            engine.delete_project_code(project).map_err(internal)?;
            (tree(&root, &head)?, 0)
        }
    };
    let acc = access(p.id, p.internal, &p.namespaces);
    let mut blobs = Blobs::open(&root)?;
    let mut indexed = 0usize;
    for (path, blob) in changes {
        let Some((sha, size)) = blob else {
            engine.delete_code(project, &path).map_err(internal)?;
            continue;
        };
        let skip = !files::wanted_path(&path)
            || size > files::MAX_FILE_BYTES
            || indexed >= files::MAX_FILES
            || u64::try_from(bytes).unwrap_or(u64::MAX) >= files::MAX_PROJECT_BYTES;
        let content = if skip {
            None
        } else {
            blobs.read(&sha, files::MAX_FILE_BYTES)?
        };
        let Some(text) = content.as_deref().and_then(files::text) else {
            engine.delete_code(project, &path).map_err(internal)?;
            continue;
        };
        bytes += i64::try_from(text.len()).unwrap_or(i64::MAX);
        indexed += 1;
        engine
            .put_code(&CodeDoc {
                access: acc.clone(),
                path,
                blob: sha,
                content: text.to_owned(),
            })
            .map_err(internal)?;
    }
    Ok(Some((Some(head), bytes)))
}

/// A push to a project's default branch queues incremental code indexing.
pub(crate) async fn pushed(pool: &PgPool, input: &bigit_server::repository::HookInput) {
    let project = match db::code_project(pool, input.project_id).await {
        Ok(Some(p)) => p,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!(error = %e, "search push lookup failed");
            return;
        }
    };
    let default = format!("refs/heads/{}", project.default_branch);
    if !input.updates.iter().any(|u| u.ref_name == default) {
        return;
    }
    let result = async {
        let mut conn = pool.acquire().await?;
        db::enqueue(&mut conn, "code", input.project_id).await
    }
    .await;
    if let Err(e) = result {
        tracing::warn!(error = %e, "code indexing not queued");
    }
}

#[cfg(test)]
mod tests;

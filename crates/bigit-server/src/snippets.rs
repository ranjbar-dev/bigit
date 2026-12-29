//! Snippets (SNIP-1): personal and project snippets, multi-file and versioned in a Git
//! repository per snippet (`snippets/<shard>/<id>.git`, branch `main`).
//!
//! Reading follows `snippet_visible`: a personal snippet is readable by its author, or by
//! every signed-in user when internal; a project snippet by project members (Guest+), or
//! by every reader of an internal project when the snippet is internal too, while the
//! project's snippets are enabled. Reporters+ create project snippets; the author or a
//! Maintainer+ edits and deletes them. Only the author edits a personal snippet.
use crate::{
    issues::{Users, internal, page_size, paged},
    markdown::{self, Context},
    namespaces::{Authorized, Bucket, lookup},
    refs::storage,
    repository_edit::identity,
};
use axum::{
    Json,
    body::Body,
    extract::{OriginalUri, Path, Query},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use bigit_core::issues as rules;
use bigit_db::{
    namespaces::{self as ns, Project},
    snippets as db,
};
use bigit_git::{
    merge::{self, Identity},
    read::{self, Reader},
    repo::Kind,
    write::{self, Action, Base},
};
use bigit_server::snippet_api as api;
use bigit_storage::upload;
use serde::Deserialize;
use std::path::PathBuf;

#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, Status>;
const BAD: Status = Status::BAD_REQUEST;
const HIDDEN: Status = Status::NOT_FOUND;
const DENIED: Status = Status::FORBIDDEN;
const CONFLICT: Status = Status::CONFLICT;
const LARGE: Status = Status::PAYLOAD_TOO_LARGE;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;

/// Most files per snippet.
pub(crate) const MAX_FILES: usize = 10;
/// Largest snippet file.
pub(crate) const MAX_FILE: usize = 1024 * 1024;
/// Largest description.
const MAX_DESCRIPTION: usize = 100 * 1024;
const BRANCH: &str = "main";

pub fn register(mut app: axum::Router) -> axum::Router {
    app = api::snippets(app, mine);
    app = api::all_snippets(app, all);
    app = api::create_snippet(app, create_personal);
    app = api::snippet(app, show_personal);
    app = api::update_snippet(app, update_personal);
    app = api::delete_snippet(app, delete_personal);
    app = api::snippet_raw(app, raw_personal);
    app = api::project_snippets(app, list_project);
    app = api::create_project_snippet(app, create_project);
    app = api::project_snippet(app, show_project);
    app = api::update_project_snippet(app, update_project);
    app = api::delete_project_snippet(app, delete_project);
    api::project_snippet_raw(app, raw_project)
}

/// A snippet file name: one path segment, valid as a tree path.
pub(crate) fn file_name_ok(name: &str) -> bool {
    !name.contains('/') && name.len() <= 255 && bigit_git::read::path_valid(name)
}

fn root(id: i64) -> Result<PathBuf> {
    storage::kind_root(Kind::Snippet, id)
}

fn git_error(e: bigit_git::Error) -> Status {
    use bigit_git::Error as E;
    match e {
        E::Stale => CONFLICT,
        E::Limit => LARGE,
        E::Invalid | E::Exists | E::Unchanged | E::NotFound => BAD,
        _ => ERROR,
    }
}

fn signed_in(a: &Authorized) -> Result<()> {
    if a.viewer > 0 {
        Ok(())
    } else {
        Err(Status::UNAUTHORIZED)
    }
}

fn title_ok(title: &str) -> Result<&str> {
    let t = title.trim();
    if t.is_empty() || t.chars().count() > 255 || t.chars().any(char::is_control) {
        return Err(BAD);
    }
    Ok(t)
}

fn description_ok(text: &str) -> Result<&str> {
    if text.len() > MAX_DESCRIPTION {
        return Err(LARGE);
    }
    Ok(text)
}

fn visibility_ok(v: &str) -> Result<&str> {
    match v {
        "private" | "internal" => Ok(v),
        _ => Err(BAD),
    }
}

fn content_ok(content: &str) -> Result<Vec<u8>> {
    if content.len() > MAX_FILE {
        return Err(LARGE);
    }
    Ok(content.as_bytes().to_vec())
}

/// Commit `actions`, check the resulting tree (one to ten files), then move `main`.
fn commit(
    id: i64,
    user: i64,
    actions: &[Action],
    message: &str,
    me: &Identity,
) -> Result<(String, Vec<String>)> {
    let root = root(id)?;
    let base = match write::branch_head(&root, BRANCH).map_err(git_error)? {
        Some(head) => Base::Branch { head },
        None => Base::NewBranch { start: None },
    };
    let update =
        write::commit(&root, BRANCH, &base, actions, message, me, me).map_err(git_error)?;
    // The files of the new commit (at most one too many), refusing directories.
    let reader = Reader::open(&root).map_err(|_| ERROR)?;
    let new = read::oid(&update.new_sha).map_err(|_| ERROR)?;
    let files = reader
        .entries(new, "", false, 0, MAX_FILES + 1)
        .map_err(|_| ERROR)?
        .into_iter()
        .map(|e| (e.kind == "blob").then_some(e.name).ok_or(BAD))
        .collect::<Result<Vec<_>>>()?;
    if files.is_empty() || files.len() > MAX_FILES {
        return Err(BAD);
    }
    merge::update_ref(&root, &merge::Authorized::by_caller(user, &update)).map_err(git_error)?;
    Ok((update.new_sha, files))
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

async fn views(a: &Authorized, rows: Vec<db::Snippet>) -> Result<Vec<api::Snippet>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let users = Users::load(&a.pool, rows.iter().map(|s| s.author_id).collect()).await?;
    let mut out = Vec::with_capacity(rows.len());
    // Pages hold one project's snippets or personal ones: resolve the path once.
    let mut path: Option<(i64, String)> = None;
    for s in rows {
        let project = match s.project_id {
            Some(pid) => {
                if path.as_ref().is_none_or(|(id, _)| *id != pid) {
                    let p = db::project_path(&a.pool, pid)
                        .await
                        .map_err(internal)?
                        .ok_or(ERROR)?;
                    path = Some((pid, p));
                }
                path.clone()
            }
            None => None,
        };
        let html = markdown::render(
            &a.pool,
            &Context {
                viewer: a.viewer,
                project: project.as_ref().map(|(id, p)| (*id, p.as_str())),
            },
            vec![s.description.clone()],
        )
        .await?
        .pop()
        .unwrap_or_default();
        let (raw_base, repository) = match &project {
            Some((pid, p)) => (
                format!("/api/v1/projects/{pid}/snippets/{}", s.id),
                format!("{p}/snippets/{}", s.id),
            ),
            None => (
                format!("/api/v1/snippets/{}", s.id),
                format!("snippets/{}", s.id),
            ),
        };
        let repository_path = format!("/{repository}.git");
        // From the configured external URL and SSH host, never from the request.
        let http_url_to_repo = crate::namespaces::clone_urls::http(&repository);
        let ssh_url_to_repo = crate::namespaces::clone_urls::ssh(&repository);
        out.push(api::Snippet {
            files: s
                .file_paths
                .iter()
                .map(|f| api::SnippetFile {
                    path: f.clone(),
                    raw_url: format!("{raw_base}/files/{BRANCH}/{}/raw", encode(f)),
                })
                .collect(),
            author: users.get(s.author_id)?,
            id: s.id,
            title: s.title,
            description: s.description,
            description_html: html,
            visibility: s.visibility,
            project_id: s.project_id,
            head_sha: s.head_sha,
            repository_path,
            http_url_to_repo,
            ssh_url_to_repo,
            created_at: s.created_at,
            updated_at: s.updated_at,
        });
    }
    Ok(out)
}

async fn one(a: &Authorized, id: i64) -> Result<Json<api::Snippet>> {
    let row = db::visible(&a.pool, a.viewer, id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    views(a, vec![row]).await?.pop().map(Json).ok_or(ERROR)
}

// --- Access ----------------------------------------------------------------------------

/// A project whose snippets the caller can read; `write` refuses archived projects.
async fn project_scope(a: &Authorized, id: &str, write: bool) -> Result<Project> {
    let p = ns::project(&a.pool, a.viewer, lookup(id)?)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if a.viewer <= 0
        || !rules::can_read_issues(p.level, p.visibility == "internal")
        || !db::enabled(&a.pool, p.id).await.map_err(internal)?
    {
        return Err(HIDDEN);
    }
    if write && p.archived {
        return Err(CONFLICT);
    }
    Ok(p)
}

/// A readable snippet of the given owner (personal: `None`).
async fn find(a: &Authorized, project: Option<i64>, id: i64) -> Result<db::Snippet> {
    let s = db::visible(&a.pool, a.viewer, id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if s.project_id != project {
        return Err(HIDDEN);
    }
    Ok(s)
}

// --- Listing ----------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    cursor: Option<i64>,
    per_page: Option<i64>,
}

impl Page {
    fn parts(&self) -> Result<(i64, i64)> {
        let before = self.cursor.unwrap_or(0);
        if before < 0 {
            return Err(BAD);
        }
        Ok((before, page_size(self.per_page)?))
    }
}

async fn respond(
    a: &Authorized,
    rows: Vec<db::Snippet>,
    size: i64,
    uri: &OriginalUri,
) -> Result<Response> {
    let items = views(a, rows).await?;
    paged(items, size, |s| s.id.to_string(), uri)
}

async fn mine(a: Authorized, Query(page): Query<Page>, uri: OriginalUri) -> Result<Response> {
    signed_in(&a)?;
    let (before, size) = page.parts()?;
    let rows = db::mine(&a.pool, a.viewer, before, size + 1)
        .await
        .map_err(internal)?;
    respond(&a, rows, size, &uri).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Explore {
    author_id: Option<i64>,
    cursor: Option<i64>,
    per_page: Option<i64>,
}

async fn all(a: Authorized, Query(q): Query<Explore>, uri: OriginalUri) -> Result<Response> {
    signed_in(&a)?;
    let page = Page {
        cursor: q.cursor,
        per_page: q.per_page,
    };
    let (before, size) = page.parts()?;
    let rows = db::personal(&a.pool, a.viewer, q.author_id, before, size + 1)
        .await
        .map_err(internal)?;
    respond(&a, rows, size, &uri).await
}

async fn list_project(
    a: Authorized,
    Path(id): Path<String>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = project_scope(&a, &id, false).await?;
    let (before, size) = page.parts()?;
    let rows = db::of_project(
        &a.pool,
        p.id,
        p.level,
        p.visibility == "internal",
        before,
        size + 1,
    )
    .await
    .map_err(internal)?;
    respond(&a, rows, size, &uri).await
}

// --- Create -----------------------------------------------------------------------------

async fn create(
    a: &Authorized,
    project: Option<&Project>,
    input: api::CreateSnippet,
) -> Result<i64> {
    let title = title_ok(&input.title)?.to_owned();
    let description = description_ok(input.description.as_deref().unwrap_or_default())?.to_owned();
    let visibility = visibility_ok(input.visibility.as_deref().unwrap_or("private"))?.to_owned();
    if input.files.is_empty() || input.files.len() > MAX_FILES {
        return Err(BAD);
    }
    let actions = input
        .files
        .iter()
        .map(|f| {
            if !file_name_ok(&f.file_path) {
                return Err(BAD);
            }
            Ok(Action::Create {
                path: f.file_path.clone(),
                content: content_ok(&f.content)?,
                executable: false,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    a.limit(Bucket::Snippet).await?;
    let me = identity(a).await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let id = db::create(
        &mut tx,
        project.map(|p| p.id),
        a.viewer,
        &title,
        &description,
        &visibility,
    )
    .await
    .map_err(internal)?;
    let user = a.viewer;
    let message = format!("Create snippet {id}");
    let (head, files) = storage::run(move || commit(id, user, &actions, &message, &me)).await?;
    db::set_files(&mut tx, id, &head, &files)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(id)
}

async fn create_personal(
    a: Authorized,
    Json(input): Json<api::CreateSnippet>,
) -> Result<Json<api::Snippet>> {
    signed_in(&a)?;
    let id = create(&a, None, input).await?;
    one(&a, id).await
}

async fn create_project(
    a: Authorized,
    Path(project): Path<String>,
    Json(input): Json<api::CreateSnippet>,
) -> Result<Json<api::Snippet>> {
    let p = project_scope(&a, &project, true).await?;
    if p.level < 20 {
        return Err(DENIED);
    }
    let id = create(&a, Some(&p), input).await?;
    one(&a, id).await
}

// --- Read -------------------------------------------------------------------------------

async fn show_personal(a: Authorized, Path(id): Path<i64>) -> Result<Json<api::Snippet>> {
    find(&a, None, id).await?;
    one(&a, id).await
}

async fn show_project(
    a: Authorized,
    Path((project, id)): Path<(String, i64)>,
) -> Result<Json<api::Snippet>> {
    let p = project_scope(&a, &project, false).await?;
    find(&a, Some(p.id), id).await?;
    one(&a, id).await
}

/// Serve a file: UTF-8 text as `text/plain`, anything else as a binary attachment;
/// never as HTML, always `nosniff` with a sandboxing CSP.
async fn raw(id: i64, reference: String, file: String) -> Result<Response> {
    if !file_name_ok(&file) {
        return Err(HIDDEN);
    }
    let name = file.clone();
    let content = storage::run(move || {
        let root = root(id)?;
        let reader = Reader::open(&root).map_err(|_| ERROR)?;
        let at = if reference == BRANCH {
            reader.resolve(BRANCH)
        } else if bigit_core::refs::oid(&reference) {
            reader.resolve(&reference)
        } else {
            return Err(HIDDEN);
        }
        .map_err(|_| HIDDEN)?;
        let f = reader
            .file(at, &name, MAX_FILE as u64)
            .map_err(|_| HIDDEN)?;
        f.content.ok_or(LARGE)
    })
    .await?;
    let text = !content.contains(&0) && std::str::from_utf8(&content).is_ok();
    let disposition = upload::content_disposition(
        if text {
            upload::Disposition::Inline
        } else {
            upload::Disposition::Attachment
        },
        &upload::sanitize_file_name(&file),
    );
    let mut headers = HeaderMap::new();
    let content_type = if text {
        "text/plain; charset=utf-8"
    } else {
        "application/octet-stream"
    };
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition).map_err(|_| ERROR)?,
    );
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(upload::UPLOAD_CSP),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    Ok((headers, Body::from(content)).into_response())
}

async fn raw_personal(
    a: Authorized,
    Path((id, reference, file)): Path<(i64, String, String)>,
) -> Result<Response> {
    find(&a, None, id).await?;
    raw(id, reference, file).await
}

async fn raw_project(
    a: Authorized,
    Path((project, id, reference, file)): Path<(String, i64, String, String)>,
) -> Result<Response> {
    let p = project_scope(&a, &project, false).await?;
    find(&a, Some(p.id), id).await?;
    raw(id, reference, file).await
}

// --- Update and delete ----------------------------------------------------------------

/// The author, or a Maintainer+ of the snippet's project.
fn writer(a: &Authorized, s: &db::Snippet, project: Option<&Project>) -> Result<()> {
    if s.author_id == a.viewer || project.is_some_and(|p| p.level >= 40) {
        Ok(())
    } else {
        Err(DENIED)
    }
}

fn file_action(f: &api::SnippetFileAction) -> Result<Action> {
    if !file_name_ok(&f.file_path) || f.previous_path.as_deref().is_some_and(|p| !file_name_ok(p)) {
        return Err(BAD);
    }
    let content = f.content.as_deref().map(content_ok).transpose()?;
    Ok(match f.action.as_str() {
        "create" => Action::Create {
            path: f.file_path.clone(),
            content: content.ok_or(BAD)?,
            executable: false,
        },
        "update" => Action::Update {
            path: f.file_path.clone(),
            content: content.ok_or(BAD)?,
            last_commit_id: None,
        },
        "delete" if content.is_none() => Action::Delete {
            path: f.file_path.clone(),
            last_commit_id: None,
        },
        "move" => Action::Move {
            from: f.previous_path.clone().ok_or(BAD)?,
            to: f.file_path.clone(),
            content,
            last_commit_id: None,
        },
        _ => return Err(BAD),
    })
}

async fn update(
    a: &Authorized,
    project: Option<&Project>,
    id: i64,
    input: api::UpdateSnippet,
) -> Result<Json<api::Snippet>> {
    let s = find(a, project.map(|p| p.id), id).await?;
    writer(a, &s, project)?;
    let title = input.title.as_deref().map(title_ok).transpose()?;
    let description = input
        .description
        .as_deref()
        .map(description_ok)
        .transpose()?;
    let visibility = input.visibility.as_deref().map(visibility_ok).transpose()?;
    let actions = match &input.files {
        Some(files) if files.is_empty() || files.len() > MAX_FILES => return Err(BAD),
        Some(files) => Some(files.iter().map(file_action).collect::<Result<Vec<_>>>()?),
        None => None,
    };
    if title.is_none() && description.is_none() && visibility.is_none() && actions.is_none() {
        return Err(BAD);
    }
    a.limit(Bucket::Commit).await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    db::update(&mut tx, id, title, description, visibility)
        .await
        .map_err(internal)?;
    if let Some(actions) = actions {
        let me = identity(a).await?;
        let user = a.viewer;
        let message = format!("Update snippet {id}");
        let (head, files) = storage::run(move || commit(id, user, &actions, &message, &me)).await?;
        db::set_files(&mut tx, id, &head, &files)
            .await
            .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    one(a, id).await
}

async fn update_personal(
    a: Authorized,
    Path(id): Path<i64>,
    Json(input): Json<api::UpdateSnippet>,
) -> Result<Json<api::Snippet>> {
    update(&a, None, id, input).await
}

async fn update_project(
    a: Authorized,
    Path((project, id)): Path<(String, i64)>,
    Json(input): Json<api::UpdateSnippet>,
) -> Result<Json<api::Snippet>> {
    let p = project_scope(&a, &project, true).await?;
    update(&a, Some(&p), id, input).await
}

async fn remove(a: &Authorized, project: Option<&Project>, id: i64) -> Result<Status> {
    let s = find(a, project.map(|p| p.id), id).await?;
    writer(a, &s, project)?;
    db::delete(&a.pool, id).await.map_err(internal)?;
    // The repository stays on disk unreachable (no row points at it); ids are never
    // reused, so it cannot be served again.
    Ok(Status::NO_CONTENT)
}

async fn delete_personal(a: Authorized, Path(id): Path<i64>) -> Result<Status> {
    remove(&a, None, id).await
}

async fn delete_project(a: Authorized, Path((project, id)): Path<(String, i64)>) -> Result<Status> {
    let p = project_scope(&a, &project, true).await?;
    remove(&a, Some(&p), id).await
}

//! Project wikis (WIKI-1). Pages are Markdown files in the project's wiki repository
//! (`<shard>/<id>.wiki.git`, created on first use, branch `main`); there are no wiki
//! tables. Every change is a commit authored by the caller, and the branch moves with a
//! compare-and-swap, so concurrent edits fail with 409 instead of overwriting each other.
//!
//! Access follows GitLab: readers of the project (Guest+, or any signed-in user on an
//! internal project) read the wiki when it is enabled; Developers+ edit it. Disabled
//! wikis and hidden projects are 404.
use crate::{
    issues::{internal, page_size},
    markdown::{self, Context, Wiki},
    namespaces::{Authorized, Bucket, lookup},
    refs::storage,
    repository_edit::identity,
};
use axum::{
    Json,
    body::{Body, to_bytes},
    extract::{OriginalUri, Path, Query},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use bigit_core::{issues as rules, wiki as names};
use bigit_db::namespaces::{self as ns, Project};
use bigit_git::{
    merge::{self, Identity},
    read::{self, Reader},
    repo::{self, Kind},
    write::{self, Action, Base},
};
use bigit_server::{repository::Commit, wiki_api as api};
use bigit_storage::{UploadSecret, upload};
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
/// Most pages listed.
const MAX_PAGES: usize = 5000;
/// Largest diff returned.
const MAX_DIFF: usize = 1024 * 1024;

pub fn register(mut app: axum::Router) -> axum::Router {
    app = api::wiki_pages(app, list);
    app = api::create_wiki_page(app, create);
    app = api::create_wiki_attachment(app, attach);
    app = api::wiki_attachment(app, attachment);
    app = api::wiki_page(app, show);
    app = api::update_wiki_page(app, update);
    app = api::delete_wiki_page(app, remove);
    app = api::wiki_page_history(app, history);
    api::wiki_page_diff(app, diff)
}

/// Wiki pages changed (a web edit or a push): open wiki pages refetch. Best effort: the
/// commit already happened.
pub(crate) async fn changed(pool: &bigit_db::PgPool, project: i64) {
    if bigit_db::events::publish(pool, "project", project, "wiki")
        .await
        .is_err()
    {
        tracing::warn!(project, "wiki change not published");
    }
}

/// The project of a wiki the caller can read; `write` needs Developer+ on an active
/// project.
pub(crate) async fn wiki_project(a: &Authorized, id: &str, write: bool) -> Result<Project> {
    let p = ns::project(&a.pool, a.viewer, lookup(id)?)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if !rules::can_read_issues(p.level, p.visibility == "internal")
        || !bigit_db::wikis::enabled(&a.pool, p.id)
            .await
            .map_err(internal)?
    {
        return Err(HIDDEN);
    }
    if write {
        if p.level < 30 {
            return Err(DENIED);
        }
        if p.archived {
            return Err(CONFLICT);
        }
    }
    Ok(p)
}

fn root(project: i64) -> Result<PathBuf> {
    storage::kind_root(Kind::Wiki, project)
}

fn git_error(e: bigit_git::Error) -> Status {
    use bigit_git::Error as E;
    match e {
        E::Stale | E::Exists => CONFLICT,
        E::Limit => LARGE,
        E::NotFound => HIDDEN,
        E::Invalid | E::Unchanged => BAD,
        _ => ERROR,
    }
}

fn read_error(e: read::Error) -> Status {
    match e {
        read::Error::Missing => HIDDEN,
        read::Error::Limit => LARGE,
        read::Error::Invalid => BAD,
        _ => ERROR,
    }
}

/// Commit `actions` on top of the wiki's current head (or as its first commit) and move
/// the branch with a compare-and-swap. Returns the new commit.
fn commit(
    project: i64,
    user: i64,
    actions: &[Action],
    message: &str,
    me: &Identity,
) -> Result<String> {
    let root = root(project)?;
    let base = match write::branch_head(&root, names::BRANCH).map_err(git_error)? {
        Some(head) => Base::Branch { head },
        None => Base::NewBranch { start: None },
    };
    let update =
        write::commit(&root, names::BRANCH, &base, actions, message, me, me).map_err(git_error)?;
    merge::update_ref(&root, &merge::Authorized::by_caller(user, &update)).map_err(git_error)?;
    Ok(update.new_sha)
}

fn slug_param(slug: &str) -> Result<&str> {
    names::valid_slug(slug).then_some(slug).ok_or(HIDDEN)
}

fn message(given: Option<String>, default: String) -> Result<String> {
    let text = given.unwrap_or(default);
    if text.trim().is_empty() || text.len() > 64 * 1024 {
        return Err(BAD);
    }
    Ok(text)
}

fn format_ok(format: Option<&str>) -> Result<()> {
    match format {
        None | Some("markdown") => Ok(()),
        Some(_) => Err(BAD),
    }
}

fn content_ok(content: &str) -> Result<()> {
    if content.len() > names::MAX_CONTENT {
        return Err(LARGE);
    }
    Ok(())
}

/// A page at `version` (a wiki commit) or the current head.
fn load(project: i64, slug: &str, version: Option<&str>) -> Result<(String, String)> {
    let root = root(project)?;
    let reader = Reader::open(&root).map_err(|_| ERROR)?;
    let at = match version {
        Some(v) if bigit_core::refs::oid(v) => reader.resolve(v).map_err(read_error)?,
        Some(_) => return Err(HIDDEN),
        None => reader.resolve(names::BRANCH).map_err(read_error)?,
    };
    let path = names::file_path(slug);
    let file = reader
        .file(at, &path, names::MAX_CONTENT as u64)
        .map_err(read_error)?;
    let content = String::from_utf8(file.content.ok_or(LARGE)?).map_err(|_| ERROR)?;
    let last = write::last_commit_for_path(&root, &at.to_string(), &path)
        .map_err(git_error)?
        .ok_or(HIDDEN)?;
    Ok((content, last))
}

async fn page_json(
    a: &Authorized,
    p: &Project,
    slug: String,
    content: String,
    last_commit_sha: String,
    render: bool,
) -> Result<api::WikiPage> {
    let rendered_html = if render {
        let html = markdown::render_wiki(
            &a.pool,
            &Context {
                viewer: a.viewer,
                project: Some((p.id, &p.full_path)),
            },
            vec![content.clone()],
            Wiki {
                pages: format!("/{}/-/wikis", p.full_path),
                files: format!("/api/v1/projects/{}/wikis/uploads", p.id),
                directory: names::directory_of(&slug).to_owned(),
            },
        )
        .await?;
        html.into_iter().next()
    } else {
        None
    };
    Ok(api::WikiPage {
        title: names::title_of(&slug),
        slug,
        format: "markdown".into(),
        content,
        rendered_html,
        last_commit_sha,
    })
}

async fn list(a: Authorized, Path(id): Path<String>) -> Result<Json<Vec<api::WikiPageEntry>>> {
    let p = wiki_project(&a, &id, false).await?;
    let project = p.id;
    let pages = storage::run(move || {
        let root = root(project)?;
        let reader = Reader::open(&root).map_err(|_| ERROR)?;
        let head = match reader.resolve(names::BRANCH) {
            Ok(head) => head,
            Err(read::Error::Missing) => return Ok(Vec::new()),
            Err(e) => return Err(read_error(e)),
        };
        let entries = reader
            .entries(head, "", true, 0, MAX_PAGES * 2)
            .map_err(read_error)?;
        let mut slugs: Vec<String> = entries
            .into_iter()
            .filter(|e| e.kind == "blob")
            .filter_map(|e| names::slug_of_path(&e.path).map(str::to_owned))
            .filter(|s| s != names::SIDEBAR)
            .take(MAX_PAGES)
            .collect();
        slugs.sort();
        Ok(slugs)
    })
    .await?;
    Ok(Json(
        pages
            .into_iter()
            .map(|slug| api::WikiPageEntry {
                title: names::title_of(&slug),
                slug,
                format: "markdown".into(),
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShowParams {
    version: Option<String>,
    render_html: Option<bool>,
}

async fn show(
    a: Authorized,
    Path((id, slug)): Path<(String, String)>,
    Query(q): Query<ShowParams>,
) -> Result<Json<api::WikiPage>> {
    let p = wiki_project(&a, &id, false).await?;
    let slug = slug_param(&slug)?.to_owned();
    let project = p.id;
    let (content, last) = {
        let slug = slug.clone();
        storage::run(move || load(project, &slug, q.version.as_deref())).await?
    };
    let page = page_json(&a, &p, slug, content, last, q.render_html.unwrap_or(false)).await?;
    Ok(Json(page))
}

async fn create(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::CreateWikiPage>,
) -> Result<Json<api::WikiPage>> {
    let p = wiki_project(&a, &id, true).await?;
    format_ok(input.format.as_deref())?;
    content_ok(&input.content)?;
    let slug = names::slug_from_title(&input.title).ok_or(BAD)?;
    let text = message(input.message, format!("Create page: {slug}"))?;
    a.limit(Bucket::Commit).await?;
    let me = identity(&a).await?;
    let (project, user) = (p.id, a.viewer);
    let action = Action::Create {
        path: names::file_path(&slug),
        content: input.content.clone().into_bytes(),
        executable: false,
    };
    let sha = storage::run(move || commit(project, user, &[action], &text, &me)).await?;
    changed(&a.pool, project).await;
    let page = page_json(&a, &p, slug, input.content, sha, true).await?;
    Ok(Json(page))
}

async fn update(
    a: Authorized,
    Path((id, slug)): Path<(String, String)>,
    Json(input): Json<api::UpdateWikiPage>,
) -> Result<Json<api::WikiPage>> {
    let p = wiki_project(&a, &id, true).await?;
    let slug = slug_param(&slug)?.to_owned();
    format_ok(input.format.as_deref())?;
    if let Some(c) = &input.content {
        content_ok(c)?;
    }
    if let Some(sha) = &input.last_commit_sha
        && !bigit_core::refs::oid(sha)
    {
        return Err(BAD);
    }
    let target = match &input.title {
        Some(title) => names::slug_from_title(title).ok_or(BAD)?,
        None => slug.clone(),
    };
    if input.content.is_none() && target == slug {
        return Err(BAD);
    }
    let text = message(input.message, format!("Update page: {target}"))?;
    a.limit(Bucket::Commit).await?;
    let me = identity(&a).await?;
    let (project, user) = (p.id, a.viewer);
    let (from, to) = (slug.clone(), target.clone());
    let new_content = input.content.clone();
    let last = input.last_commit_sha.clone();
    let (sha, content) = storage::run(move || {
        // The current content, which also makes a missing page 404 before writing.
        let (current, _) = load(project, &from, None)?;
        let action = if from == to {
            Action::Update {
                path: names::file_path(&from),
                content: new_content.clone().unwrap_or_default().into_bytes(),
                last_commit_id: last,
            }
        } else {
            Action::Move {
                from: names::file_path(&from),
                to: names::file_path(&to),
                content: new_content.clone().map(String::into_bytes),
                last_commit_id: last,
            }
        };
        let sha = commit(project, user, &[action], &text, &me)?;
        Ok((sha, new_content.unwrap_or(current)))
    })
    .await?;
    changed(&a.pool, project).await;
    let page = page_json(&a, &p, target, content, sha, true).await?;
    Ok(Json(page))
}

async fn remove(a: Authorized, Path((id, slug)): Path<(String, String)>) -> Result<Status> {
    let p = wiki_project(&a, &id, true).await?;
    let slug = slug_param(&slug)?.to_owned();
    a.limit(Bucket::Commit).await?;
    let me = identity(&a).await?;
    let (project, user) = (p.id, a.viewer);
    storage::run(move || {
        let action = Action::Delete {
            path: names::file_path(&slug),
            last_commit_id: None,
        };
        commit(
            project,
            user,
            &[action],
            &format!("Delete page: {slug}"),
            &me,
        )
    })
    .await?;
    changed(&a.pool, project).await;
    Ok(Status::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryParams {
    cursor: Option<usize>,
    per_page: Option<i64>,
}

async fn history(
    a: Authorized,
    Path((id, slug)): Path<(String, String)>,
    Query(q): Query<HistoryParams>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = wiki_project(&a, &id, false).await?;
    let slug = slug_param(&slug)?.to_owned();
    let size = page_size(q.per_page)?;
    let offset = q.cursor.unwrap_or(0);
    if offset > 100_000 {
        return Err(BAD);
    }
    let project = p.id;
    let rows = storage::run(move || {
        let root = root(project)?;
        let reader = Reader::open(&root).map_err(|_| ERROR)?;
        let head = reader.resolve(names::BRANCH).map_err(read_error)?;
        reader
            .commits(
                &head.to_string(),
                Some(&names::file_path(&slug)),
                offset,
                size as usize + 1,
                None,
                None,
            )
            .map_err(read_error)
    })
    .await?;
    if rows.is_empty() && offset == 0 {
        return Err(HIDDEN);
    }
    let commits: Vec<(usize, Commit)> = rows
        .into_iter()
        .enumerate()
        .map(|(i, c)| {
            (
                offset + i + 1,
                Commit {
                    title: c.message.lines().next().unwrap_or_default().into(),
                    id: c.id,
                    message: c.message,
                    parent_ids: c.parent_ids,
                    author_name: c.author_name,
                    author_email: c.author_email,
                    authored_at: c.authored_at,
                    committer_name: c.committer_name,
                    committer_email: c.committer_email,
                    committed_at: c.committed_at,
                    author_user: None,
                    committer_user: None,
                },
            )
        })
        .collect();
    let mut commits = commits;
    crate::commit_users::attach(
        &a.pool,
        a.viewer,
        &mut commits.iter_mut().map(|(_, c)| c).collect::<Vec<_>>(),
    )
    .await
    .map_err(|_| ERROR)?;
    let keys: Vec<(String, usize)> = commits.iter().map(|(n, c)| (c.id.clone(), *n)).collect();
    crate::issues::paged(
        commits.into_iter().map(|(_, c)| c).collect(),
        size,
        |c: &Commit| {
            keys.iter()
                .find(|(id, _)| *id == c.id)
                .map(|(_, n)| n.to_string())
                .unwrap_or_default()
        },
        &uri,
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiffParams {
    from: String,
    to: Option<String>,
}

async fn diff(
    a: Authorized,
    Path((id, slug)): Path<(String, String)>,
    Query(q): Query<DiffParams>,
) -> Result<Json<api::WikiDiff>> {
    let p = wiki_project(&a, &id, false).await?;
    let slug = slug_param(&slug)?.to_owned();
    if !bigit_core::refs::oid(&q.from) || q.to.as_deref().is_some_and(|t| !bigit_core::refs::oid(t))
    {
        return Err(BAD);
    }
    let project = p.id;
    let out = storage::run(move || {
        let root = root(project)?;
        let reader = Reader::open(&root).map_err(|_| ERROR)?;
        // Both ends must be reachable wiki commits.
        let from = reader.resolve(&q.from).map_err(read_error)?.to_string();
        let to = match q.to.as_deref() {
            Some(t) => reader.resolve(t).map_err(read_error)?,
            None => reader.resolve(names::BRANCH).map_err(read_error)?,
        }
        .to_string();
        let path = names::file_path(&slug);
        let bytes = read::bounded(
            repo::command(&root).args([
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-renames",
                &from,
                &to,
                "--",
                &path,
            ]),
            MAX_DIFF,
        )
        .map_err(read_error)?;
        Ok(api::WikiDiff {
            from,
            to,
            diff: String::from_utf8_lossy(&bytes).into_owned(),
        })
    })
    .await?;
    Ok(Json(out))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttachParams {
    filename: String,
}

async fn attach(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<AttachParams>,
    body: Body,
) -> Result<Json<api::WikiAttachment>> {
    let p = wiki_project(&a, &id, true).await?;
    if q.filename.is_empty() || q.filename.len() > 1024 || q.filename.contains('\0') {
        return Err(BAD);
    }
    let name = upload::sanitize_file_name(&q.filename);
    a.limit(Bucket::Upload).await?;
    let bytes = to_bytes(body, write::MAX_FILE).await.map_err(|_| LARGE)?;
    if bytes.is_empty() {
        return Err(BAD);
    }
    let kind = upload::sniff(&bytes[..bytes.len().min(upload::SNIFF_LEN)]);
    let secret = UploadSecret::generate();
    let path = format!("{}/{}/{name}", names::UPLOADS, secret.as_str());
    if !names::pushable_path(&path) {
        return Err(BAD);
    }
    let me = identity(&a).await?;
    let (project, user) = (p.id, a.viewer);
    let file_path = path.clone();
    let text = format!("Upload attachment {name}");
    storage::run(move || {
        let action = Action::Create {
            path: file_path,
            content: bytes.to_vec(),
            executable: false,
        };
        commit(project, user, &[action], &text, &me)
    })
    .await?;
    changed(&a.pool, project).await;
    let markdown = if kind.is_inline_image() {
        format!("![{name}]({path})")
    } else {
        format!("[{name}]({path})")
    };
    Ok(Json(api::WikiAttachment {
        file_name: name,
        file_path: path.clone(),
        branch: names::BRANCH.into(),
        link: api::WikiAttachmentLink {
            url: path,
            markdown,
        },
    }))
}

async fn attachment(
    a: Authorized,
    Path((id, secret, filename)): Path<(String, String, String)>,
) -> Result<Response> {
    let p = wiki_project(&a, &id, false).await?;
    let secret = UploadSecret::parse(&secret).ok_or(HIDDEN)?;
    let path = format!("{}/{}/{filename}", names::UPLOADS, secret.as_str());
    if !names::pushable_path(&path) {
        return Err(HIDDEN);
    }
    let project = p.id;
    let content = storage::run(move || {
        let root = root(project)?;
        let reader = Reader::open(&root).map_err(|_| ERROR)?;
        let head = reader.resolve(names::BRANCH).map_err(read_error)?;
        let file = reader
            .file(head, &path, write::MAX_FILE as u64)
            .map_err(read_error)?;
        file.content.ok_or(HIDDEN)
    })
    .await?;
    let kind = upload::sniff(&content[..content.len().min(upload::SNIFF_LEN)]);
    let mut headers = HeaderMap::new();
    for (name, value) in upload::serve_headers(kind, &filename) {
        headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_str(&value).map_err(|_| ERROR)?,
        );
    }
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    Ok((headers, Body::from(content)).into_response())
}

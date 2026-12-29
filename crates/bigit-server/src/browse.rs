use crate::{namespaces::Authorized, refs::storage};
use axum::{
    Json, Router,
    body::Body,
    extract::{OriginalUri, Path, Query},
    http::{HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use bigit_git::{
    read::{self, Reader},
    repo,
};
use bigit_server::repository::{self as api, Commit, RepositoryFile, TreeEntry};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, process::Stdio};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio_util::io::ReaderStream;

mod changes;
#[cfg(test)]
mod tests;
type Result<T> = std::result::Result<T, Status>;
const BAD: Status = Status::BAD_REQUEST;
const MISSING: Status = Status::NOT_FOUND;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;
const LARGE: Status = Status::PAYLOAD_TOO_LARGE;
fn error(e: read::Error) -> Status {
    match e {
        read::Error::Missing => MISSING,
        read::Error::Limit => LARGE,
        read::Error::Invalid => BAD,
        read::Error::Corrupt => Status::UNPROCESSABLE_ENTITY,
        _ => ERROR,
    }
}

pub fn register(mut r: Router) -> Router {
    r = api::tree(r, tree);
    r = api::tree_commits(r, tree_commits);
    r = api::summary(r, summary);
    r = api::file(r, file);
    r = api::raw_file(r, raw);
    r = api::languages(r, languages);
    r = api::commit(r, commit);
    r = api::commits(r, commits);
    r = api::commit_signature(r, signature);
    r = api::archive_zip(r, archive::<true>);
    r = api::archive_tar(r, archive::<false>);
    r = api::checksums(r, checksums);
    r = api::blame(r, changes::blame);
    r = api::commit_diff(r, changes::diff);
    api::compare(r, changes::compare)
}

#[derive(Deserialize, Default)]
struct Options {
    #[serde(rename = "ref")]
    reference: Option<String>,
    sha: Option<String>,
    path: Option<String>,
    recursive: Option<bool>,
    cursor: Option<usize>,
    per_page: Option<usize>,
    since: Option<String>,
    until: Option<String>,
}
#[derive(Clone, Copy)]
struct Page {
    offset: usize,
    count: usize,
}
impl Options {
    fn page(&self) -> Result<Page> {
        let offset = self.cursor.unwrap_or(0);
        let count = self.per_page.unwrap_or(20);
        if offset > 1_000_000 || !(1..=100).contains(&count) {
            return Err(BAD);
        }
        Ok(Page { offset, count })
    }
}
impl Page {
    fn respond<T: Serialize>(&self, mut rows: Vec<T>, uri: OriginalUri) -> Result<Response> {
        let more = rows.len() > self.count;
        rows.truncate(self.count);
        self.respond_with(rows, more, uri)
    }
    fn respond_with<T: Serialize>(
        &self,
        rows: Vec<T>,
        more: bool,
        uri: OriginalUri,
    ) -> Result<Response> {
        let mut response = Json(rows).into_response();
        if more {
            let next = (self.offset + self.count).to_string();
            let mut params = uri
                .query()
                .unwrap_or_default()
                .split('&')
                .filter(|s| !s.starts_with("cursor=") && !s.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>();
            params.push(format!("cursor={next}"));
            let link = format!("<{}?{}>; rel=\"next\"", uri.path(), params.join("&"));
            response.headers_mut().insert(
                "x-next-cursor",
                HeaderValue::from_str(&next).map_err(|_| ERROR)?,
            );
            response
                .headers_mut()
                .insert(header::LINK, HeaderValue::from_str(&link).map_err(|_| BAD)?);
        }
        Ok(response)
    }
}
fn timestamp(value: Option<&str>) -> Result<Option<i64>> {
    value
        .map(|s| {
            OffsetDateTime::parse(s, &Rfc3339)
                .map(|v| v.unix_timestamp())
                .map_err(|_| BAD)
        })
        .transpose()
}
fn commit_info(row: read::Commit) -> Commit {
    Commit {
        id: row.id,
        title: row.message.lines().next().unwrap_or_default().into(),
        message: row.message,
        parent_ids: row.parent_ids,
        author_name: row.author_name,
        author_email: row.author_email,
        authored_at: row.authored_at,
        committer_name: row.committer_name,
        committer_email: row.committer_email,
        committed_at: row.committed_at,
        author_user: None,
        committer_user: None,
    }
}
async fn tree(
    auth: Authorized,
    Path(id): Path<String>,
    Query(opt): Query<Options>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = auth.repository(&id, 20).await?;
    let page = opt.page()?;
    let rows = storage::run(move || {
        let root = storage::root(p.id)?;
        let reader = Reader::open(&root).map_err(error)?;
        let path = opt.path.as_deref().unwrap_or_default();
        let name = opt.reference.unwrap_or(p.default_branch.clone());
        let target = match reader.resolve(&name) {
            Err(read::Error::Missing) if name == p.default_branch && path.is_empty() => {
                return Ok(vec![]);
            }
            result => result.map_err(error)?,
        };
        let entries = reader
            .entries(
                target,
                path,
                opt.recursive.unwrap_or(false),
                page.offset,
                page.count + 1,
            )
            .map_err(error)?;
        Ok(entries
            .into_iter()
            .map(|e| TreeEntry {
                id: e.id,
                name: e.name,
                path: e.path,
                kind: e.kind.into(),
                mode: e.mode,
            })
            .collect())
    })
    .await?;
    page.respond(rows, uri)
}
/// The last commit of each entry of a directory, for the same pages as `tree` but at most
/// 25 entries at a time, because each needs a walk of the history.
async fn tree_commits(
    auth: Authorized,
    Path(id): Path<String>,
    Query(mut opt): Query<Options>,
    uri: OriginalUri,
) -> Result<Response> {
    const MAX: usize = 25;
    let p = auth.repository(&id, 20).await?;
    let count = *opt.per_page.get_or_insert(MAX);
    if count > MAX {
        return Err(BAD);
    }
    let page = opt.page()?;
    let (rows, more) = storage::run(move || {
        let root = storage::root(p.id)?;
        let reader = Reader::open(&root).map_err(error)?;
        let path = opt.path.as_deref().unwrap_or_default();
        let name = opt.reference.as_deref().unwrap_or(&p.default_branch);
        let target = match reader.resolve(name) {
            Err(read::Error::Missing) if name == p.default_branch && path.is_empty() => {
                return Ok((vec![], false));
            }
            result => result.map_err(error)?,
        };
        let mut paths: Vec<String> = reader
            .entries(target, path, false, page.offset, page.count + 1)
            .map_err(error)?
            .into_iter()
            .map(|e| e.path)
            .collect();
        let more = paths.len() > page.count;
        paths.truncate(page.count);
        let commits = reader.last_commits(target, &paths).map_err(error)?;
        let rows: Vec<api::TreeCommit> = paths
            .into_iter()
            .zip(commits)
            .map(|(path, c)| api::TreeCommit {
                path,
                title: c.message.lines().next().unwrap_or_default().into(),
                commit_id: c.id,
                committed_at: c.committed_at,
            })
            .collect();
        Ok((rows, more))
    })
    .await?;
    page.respond_with(rows, more, uri)
}

/// The first root entry called `name`, alone or with a text extension, in any case.
fn well_known(entries: &[read::Entry], names: &[&str]) -> Option<String> {
    entries
        .iter()
        .filter(|e| e.kind == "blob")
        .find(|e| {
            let lower = e.name.to_ascii_lowercase();
            let (stem, extension) = lower.split_once('.').unwrap_or((&lower, ""));
            names.contains(&stem) && matches!(extension, "" | "md" | "markdown" | "txt" | "rst")
        })
        .map(|e| e.path.clone())
}

async fn summary(auth: Authorized, Path(id): Path<String>) -> Result<Json<api::RepositorySummary>> {
    let p = auth.repository(&id, 20).await?;
    let facts = bigit_db::namespaces::project_facts(&auth.pool, p.id)
        .await
        .map_err(|_| ERROR)?
        .ok_or(MISSING)?;
    storage::run(move || {
        let root = storage::root(p.id)?;
        let reader = Reader::open(&root).map_err(error)?;
        let head = match reader.resolve(&p.default_branch) {
            Err(read::Error::Missing) => None,
            v => Some(v.map_err(error)?),
        };
        let stats = read::statistics(&root, head).map_err(error)?;
        let entries = match head {
            Some(head) => reader.entries(head, "", false, 0, 10_000).map_err(error)?,
            None => Vec::new(),
        };
        // As pipelines look for it: the configured path, then GitLab's.
        let ci_config = match head {
            Some(head) => [facts.ci_config_path.as_str(), ".gitlab-ci.yml"]
                .into_iter()
                .find(|path| reader.file(head, path, 0).is_ok())
                .map(str::to_owned),
            None => None,
        };
        Ok(Json(api::RepositorySummary {
            commit_count: stats.commits,
            branch_count: stats.branches,
            tag_count: stats.tags,
            repository_size: stats.bytes,
            readme: well_known(&entries, &["readme"]),
            license: well_known(&entries, &["license", "licence", "copying"]),
            changelog: well_known(&entries, &["changelog", "changes", "history", "news"]),
            contributing: well_known(&entries, &["contributing"]),
            ci_config,
            created_at: facts.created_at,
        }))
    })
    .await
}
async fn file(
    auth: Authorized,
    Path((id, path)): Path<(String, String)>,
    Query(opt): Query<Options>,
) -> Result<Json<RepositoryFile>> {
    let p = auth.repository(&id, 20).await?;
    storage::run(move || {
        let root = storage::root(p.id)?;
        let reader = Reader::open(&root).map_err(error)?;
        let reference = opt.reference.as_deref().unwrap_or(&p.default_branch);
        let target = reader.resolve(reference).map_err(error)?;
        let f = reader.file(target, &path, 1024 * 1024).map_err(error)?;
        let rendered_html = if path.to_ascii_lowercase().ends_with(".md")
            || path.to_ascii_lowercase().ends_with(".markdown")
        {
            f.content
                .as_deref()
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .map(|text| {
                    let is_directory =
                        |path: &str| reader.entries(target, path, false, 0, 1).is_ok();
                    let options = bigit_markdown::RenderOptions {
                        repository: Some(bigit_markdown::RepositoryLinks {
                            pages: &format!("/{}/-", p.full_path),
                            files: &format!("/api/v1/projects/{}/repository/files", p.id),
                            reference,
                            directory: path.rsplit_once('/').map_or("", |(d, _)| d),
                            is_directory: &is_directory,
                        }),
                        image_proxy: Some(crate::images::PROXY),
                        ..Default::default()
                    };
                    bigit_markdown::render(text, &options)
                })
        } else {
            None
        };
        Ok(Json(RepositoryFile {
            id: f.id,
            size: f.size,
            sha256: f.content.as_deref().map(bigit_git::checksum::sha256),
            path,
            rendered_html,
            content: f.content.map(|v| STANDARD.encode(v)),
            encoding: "base64".into(),
        }))
    })
    .await
}
async fn raw(
    auth: Authorized,
    Path((id, path)): Path<(String, String)>,
    Query(opt): Query<Options>,
) -> Result<Response> {
    let p = auth.repository(&id, 20).await?;
    let name = path.rsplit('/').next().unwrap_or_default().to_owned();
    // Images carry their type, so pages (a README) can show them; opened on their own they
    // are still sandboxed attachments like every other file.
    let kind = image_type(&name);
    let (cmd, image) = storage::run(move || {
        let root = storage::root(p.id)?;
        let reader = Reader::open(&root).map_err(error)?;
        let target = reader
            .resolve(opt.reference.as_deref().unwrap_or(&p.default_branch))
            .map_err(error)?;
        let most = if kind.is_some() { MAX_IMAGE } else { 0 };
        let f = reader.file(target, &path, most).map_err(error)?;
        let mut cmd = repo::command(&root);
        cmd.args(["cat-file", "blob", &f.id]);
        Ok((cmd, f.content))
    })
    .await?;
    if let (Some(kind), Some(image)) = (kind, image) {
        let mut headers = crate::uploads::download_headers(kind, &name);
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(crate::images::SVG_CSP),
        );
        return Ok((headers, image).into_response());
    }
    download(cmd, &name)
}
/// Largest repository image served with its type (without a Git process of its own).
const MAX_IMAGE: u64 = 10 * 1024 * 1024;

fn image_type(name: &str) -> Option<&'static str> {
    let (_, extension) = name.rsplit_once('.')?;
    Some(match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        _ => return None,
    })
}
async fn archive<const ZIP: bool>(
    auth: Authorized,
    Path(id): Path<String>,
    Query(opt): Query<Options>,
) -> Result<Response> {
    let p = auth.repository(&id, 20).await?;
    let cmd = storage::run(move || {
        let root = storage::root(p.id)?;
        let reader = Reader::open(&root).map_err(error)?;
        let target = reader
            .resolve(opt.sha.as_deref().unwrap_or(&p.default_branch))
            .map_err(error)?;
        let mut cmd = repo::command(&root);
        cmd.args([
            "archive",
            if ZIP {
                "--format=zip"
            } else {
                "--format=tar.gz"
            },
            "--prefix=repository/",
            &target.to_string(),
        ]);
        Ok(cmd)
    })
    .await?;
    download(
        cmd,
        if ZIP {
            "repository.zip"
        } else {
            "repository.tar.gz"
        },
    )
}

/// `SHA256SUMS` of a revision. Reads every file, so few run at a time; the limit is the
/// same refusal as for other downloads.
async fn checksums(
    auth: Authorized,
    Path(id): Path<String>,
    Query(opt): Query<Options>,
) -> Result<Response> {
    static RUNS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let p = auth.repository(&id, 20).await?;
    let permit = RUNS.try_acquire().map_err(|_| Status::TOO_MANY_REQUESTS)?;
    let manifest = storage::run(move || {
        let _permit = permit;
        let root = storage::root(p.id)?;
        let target = Reader::open(&root)
            .map_err(error)?
            .resolve(opt.sha.as_deref().unwrap_or(&p.default_branch))
            .map_err(error)?;
        bigit_git::checksum::manifest(&root, target).map_err(|e| {
            if matches!(e, read::Error::Corrupt) {
                tracing::error!(project = p.id, commit = %target, "repository integrity check failed");
            }
            error(e)
        })
    })
    .await?;
    Ok((
        crate::uploads::download_headers("application/octet-stream", "SHA256SUMS"),
        manifest,
    )
        .into_response())
}

/// Streams a Git command's output as a sandboxed attachment (BR-1: the same header set
/// as uploads, `crate::uploads::download_headers`).
fn download(cmd: std::process::Command, file_name: &str) -> Result<Response> {
    static STREAMS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);
    let permit = STREAMS
        .try_acquire()
        .map_err(|_| Status::TOO_MANY_REQUESTS)?;
    let mut child = tokio::process::Command::from(cmd)
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| ERROR)?;
    let output = child.stdout.take().ok_or(ERROR)?;
    let stream = ReaderStream::new(output);
    tokio::spawn(async move {
        let _permit = permit;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(300), child.wait()).await;
    });
    Ok((
        crate::uploads::download_headers("application/octet-stream", file_name),
        Body::from_stream(stream),
    )
        .into_response())
}

async fn commit(auth: Authorized, Path((id, sha)): Path<(String, String)>) -> Result<Json<Commit>> {
    let p = auth.repository(&id, 20).await?;
    let mut row = storage::run(move || {
        let root = storage::root(p.id)?;
        let reader = Reader::open(&root).map_err(error)?;
        let target = reader.resolve(&sha).map_err(error)?;
        Ok(commit_info(reader.commit(target).map_err(error)?))
    })
    .await?;
    crate::commit_users::attach(&auth.pool, auth.viewer, &mut [&mut row])
        .await
        .map_err(|_| ERROR)?;
    Ok(Json(row))
}
async fn signature(
    auth: Authorized,
    Path((id, sha)): Path<(String, String)>,
) -> Result<Json<api::Signature>> {
    let p = auth.repository(&id, 20).await?;
    let target = storage::run(move || {
        let root = storage::root(p.id)?;
        Ok(Reader::open(&root)
            .map_err(error)?
            .resolve(&sha)
            .map_err(error)?
            .to_string())
    })
    .await?;
    crate::signatures::verify(&auth.pool, p.id, &target, None)
        .await
        .map(Json)
        .map_err(|_| ERROR)
}
async fn commits(
    auth: Authorized,
    Path(id): Path<String>,
    Query(opt): Query<Options>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = auth.repository(&id, 20).await?;
    let page = opt.page()?;
    let mut rows: Vec<Commit> = storage::run(move || {
        let root = storage::root(p.id)?;
        let reader = Reader::open(&root).map_err(error)?;
        let name = opt.reference.as_deref().unwrap_or(&p.default_branch);
        let target = match reader.resolve(name) {
            Err(read::Error::Missing) if name == p.default_branch => return Ok(vec![]),
            v => v.map_err(error)?,
        };
        let commits = reader
            .commits(
                &target.to_string(),
                opt.path.as_deref(),
                page.offset,
                page.count + 1,
                timestamp(opt.since.as_deref())?,
                timestamp(opt.until.as_deref())?,
            )
            .map_err(error)?;
        Ok(commits.into_iter().map(commit_info).collect())
    })
    .await?;
    rows.truncate(page.count + 1);
    crate::commit_users::attach(
        &auth.pool,
        auth.viewer,
        &mut rows.iter_mut().collect::<Vec<_>>(),
    )
    .await
    .map_err(|_| ERROR)?;
    page.respond(rows, uri)
}
async fn languages(
    auth: Authorized,
    Path(id): Path<String>,
) -> Result<Json<BTreeMap<String, f64>>> {
    let p = auth.repository(&id, 20).await?;
    storage::run(move || {
        let root = storage::root(p.id)?;
        let reader = Reader::open(&root).map_err(error)?;
        let mut result = BTreeMap::<String, f64>::new();
        let target = match reader.resolve(&p.default_branch) {
            Err(read::Error::Missing) => return Ok(Json(result)),
            v => v.map_err(error)?,
        };
        let data = read::bounded(
            repo::command(&root).args(["ls-tree", "-r", "-l", "-z", &target.to_string()]),
            16 * 1024 * 1024,
        )
        .map_err(error)?;
        let mut total = 0.0;
        for row in data.split(|b| *b == 0) {
            let Ok(s) = std::str::from_utf8(row) else {
                continue;
            };
            let Some((meta, path)) = s.split_once('\t') else {
                continue;
            };
            let Some(size) = meta
                .split_ascii_whitespace()
                .nth(3)
                .and_then(|v| v.parse::<u64>().ok())
            else {
                continue;
            };
            let Some((_, ext)) = path.rsplit_once('.') else {
                continue;
            };
            let name = match ext {
                "rs" => "Rust",
                "ts" | "tsx" => "TypeScript",
                "js" | "jsx" | "mjs" => "JavaScript",
                "go" => "Go",
                "py" => "Python",
                "java" => "Java",
                "c" | "h" => "C",
                "cc" | "cpp" | "hpp" => "C++",
                "cs" => "C#",
                "rb" => "Ruby",
                "php" => "PHP",
                "html" => "HTML",
                "css" => "CSS",
                "sh" => "Shell",
                "swift" => "Swift",
                "kt" => "Kotlin",
                "sql" => "SQL",
                _ => continue,
            };
            *result.entry(name.into()).or_default() += size as f64;
            total += size as f64;
        }
        if total > 0.0 {
            for n in result.values_mut() {
                *n = (*n * 10000.0 / total).round() / 100.0;
            }
        }
        Ok(Json(result))
    })
    .await
}

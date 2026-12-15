//! Versions, commits, changes (per version or between two versions), single-file expand,
//! raw patch and viewed files. Diffs come from `bigit_git::diff` with GitLab's limits.
use super::*;
use axum::{
    extract::{Path, Query},
    http::{HeaderMap, HeaderValue, header},
};
use bigit_git::diff::{self as git_diff, DiffLimits, FileDiff};
use serde::Deserialize;

pub(super) fn register(mut app: axum::Router) -> axum::Router {
    app = api::merge_request_versions(app, versions);
    app = api::merge_request_commits(app, commits);
    app = api::merge_request_changes(app, changes);
    app = api::merge_request_diff_file(app, file);
    app = api::merge_request_raw_diffs(app, raw);
    api::merge_request_files_viewed(app, files_viewed)
}

/// Largest raw patch served.
const MAX_PATCH: usize = 10 * 1024 * 1024;

fn version_view(v: db::Version) -> api::MergeRequestVersion {
    api::MergeRequestVersion {
        id: v.id,
        head_commit_sha: v.head_sha,
        base_commit_sha: v.base_sha,
        start_commit_sha: v.start_sha,
        commits_count: v.commits_count,
        created_at: v.created_at,
    }
}

async fn versions(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
) -> Result<Json<Vec<api::MergeRequestVersion>>> {
    let p = project(&a, &id, false).await?;
    let m = readable(&a, &p, iid).await?;
    let rows = db::versions(&a.pool, m.id).await.map_err(internal)?;
    Ok(Json(rows.into_iter().map(version_view).collect()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitPage {
    cursor: Option<String>,
    per_page: Option<i64>,
}

async fn commits(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Query(q): Query<CommitPage>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = project(&a, &id, false).await?;
    let m = readable(&a, &p, iid).await?;
    let size = page_size(q.per_page)?;
    let skip = q
        .cursor
        .as_deref()
        .map(|c| c.parse::<usize>().ok().ok_or(BAD))
        .transpose()?
        .unwrap_or(0);
    if skip >= bigit_git::compare::MAX_COMMITS {
        return Err(BAD);
    }
    let version = db::version(&a.pool, m.id, None)
        .await
        .map_err(internal)?
        .ok_or(ERROR)?;
    let project_id = p.id;
    let page = storage::run(move || {
        let root = storage::root(project_id)?;
        bigit_git::compare::commits(
            &root,
            Some(&version.base_sha),
            &version.head_sha,
            skip,
            size as usize,
        )
        .map_err(git_error)
    })
    .await?;
    let found = crate::commit_users::resolve(
        &a.pool,
        a.viewer,
        page.commits
            .iter()
            .flat_map(|c| [c.author_email.as_str(), c.committer_email.as_str()]),
    )
    .await
    .map_err(internal)?;
    let items: Vec<api::MergeRequestCommit> = page
        .commits
        .into_iter()
        .map(|c| api::MergeRequestCommit {
            author_user: found.get(&c.author_email),
            committer_user: found.get(&c.committer_email),
            short_id: c.id.chars().take(8).collect(),
            id: c.id,
            title: c.title,
            message: c.message,
            parent_ids: c.parent_ids,
            author_name: c.author_name,
            author_email: c.author_email,
            authored_date: c.authored_at,
            committer_name: c.committer_name,
            committer_email: c.committer_email,
            committed_date: c.committed_at,
        })
        .collect();
    let mut headers = HeaderMap::new();
    if let Some(next) = page.next_skip {
        let mut query: Vec<&str> = uri
            .0
            .query()
            .unwrap_or("")
            .split('&')
            .filter(|s| !s.is_empty() && !s.starts_with("cursor=") && !s.starts_with("per_page="))
            .collect();
        let tail = format!("per_page={size}&cursor={next}");
        query.push(&tail);
        let link = format!("<{}?{}>; rel=\"next\"", uri.0.path(), query.join("&"));
        headers.insert("x-next-cursor", HeaderValue::from(next));
        headers.insert("link", HeaderValue::from_str(&link).map_err(|_| BAD)?);
    }
    Ok((headers, Json(items)).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Versions {
    version_id: Option<i64>,
    start_version_id: Option<i64>,
}

/// The version shown and the commit it is compared against.
async fn compared(
    a: &Authorized,
    mr: i64,
    version_id: Option<i64>,
    start_version_id: Option<i64>,
) -> Result<(db::Version, Option<db::Version>, String)> {
    if version_id.is_some_and(|v| v <= 0) || start_version_id.is_some_and(|v| v <= 0) {
        return Err(BAD);
    }
    let version = db::version(&a.pool, mr, version_id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let start = match start_version_id {
        Some(s) => {
            let start = db::version(&a.pool, mr, Some(s))
                .await
                .map_err(internal)?
                .ok_or(HIDDEN)?;
            if start.id >= version.id {
                return Err(BAD);
            }
            Some(start)
        }
        None => None,
    };
    let base = start
        .as_ref()
        .map_or_else(|| version.base_sha.clone(), |s| s.head_sha.clone());
    Ok((version, start, base))
}

pub(super) fn file_view(f: FileDiff, viewed: &HashMap<String, String>) -> api::DiffFile {
    let s = f.stat;
    let status = s.status.as_str().to_owned();
    api::DiffFile {
        viewed: viewed
            .get(&s.new_path)
            .is_some_and(|blob| *blob == s.new_id),
        new_file: status == "added",
        deleted_file: status == "deleted",
        renamed_file: status == "renamed",
        status,
        old_path: s.old_path,
        new_path: s.new_path,
        old_mode: s.old_mode,
        new_mode: s.new_mode,
        old_id: s.old_id,
        new_id: s.new_id,
        similarity: s.similarity,
        additions: s.additions,
        deletions: s.deletions,
        binary: s.binary,
        file_hash: s.file_hash,
        too_large: f.too_large,
        collapsed: f.collapsed,
        submodule: f.submodule,
        hunks: f
            .hunks
            .into_iter()
            .map(|h| api::DiffHunk {
                old_start: h.old_start,
                old_lines: h.old_lines,
                new_start: h.new_start,
                new_lines: h.new_lines,
                header: h.header,
                lines: h
                    .lines
                    .into_iter()
                    .map(|l| api::DiffLine {
                        kind: l.kind.as_str().to_owned(),
                        old_line: l.old_line,
                        new_line: l.new_line,
                        text: l.text,
                        no_newline: l.no_newline,
                        line_code: l.line_code,
                    })
                    .collect(),
            })
            .collect(),
    }
}

async fn viewed_files(a: &Authorized, mr: i64) -> Result<HashMap<String, String>> {
    Ok(db::viewed(&a.pool, mr, a.viewer)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|v| (v.path, v.blob_sha))
        .collect())
}

async fn changes(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Query(q): Query<Versions>,
) -> Result<Json<api::MergeRequestChanges>> {
    let p = project(&a, &id, false).await?;
    let m = readable(&a, &p, iid).await?;
    let (version, start, base) = compared(&a, m.id, q.version_id, q.start_version_id).await?;
    let viewed = viewed_files(&a, m.id).await?;
    let (project_id, head) = (p.id, version.head_sha.clone());
    let diff_base = base.clone();
    let diff = storage::run(move || {
        let root = storage::root(project_id)?;
        git_diff::diff(&root, &diff_base, &head, &DiffLimits::default()).map_err(git_error)
    })
    .await?;
    Ok(Json(api::MergeRequestChanges {
        version_id: version.id,
        start_version_id: start.map(|s| s.id),
        diff_refs: api::DiffRefs {
            base_sha: base,
            head_sha: version.head_sha,
            start_sha: version.start_sha,
        },
        total_files: diff.total_files,
        overflow: diff.overflow,
        additions: diff.additions,
        deletions: diff.deletions,
        files: diff
            .files
            .into_iter()
            .map(|f| file_view(f, &viewed))
            .collect(),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileQuery {
    old_path: String,
    new_path: String,
    version_id: Option<i64>,
    start_version_id: Option<i64>,
}

async fn file(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Query(q): Query<FileQuery>,
) -> Result<Json<api::DiffFile>> {
    let p = project(&a, &id, false).await?;
    let m = readable(&a, &p, iid).await?;
    if !bigit_git::tree_path_valid(&q.old_path) || !bigit_git::tree_path_valid(&q.new_path) {
        return Err(BAD);
    }
    let (version, _, base) = compared(&a, m.id, q.version_id, q.start_version_id).await?;
    let viewed = viewed_files(&a, m.id).await?;
    let project_id = p.id;
    let f = storage::run(move || {
        let root = storage::root(project_id)?;
        git_diff::file_diff(
            &root,
            &base,
            &version.head_sha,
            &q.old_path,
            &q.new_path,
            &DiffLimits::default(),
        )
        .map_err(git_error)
    })
    .await?;
    Ok(Json(file_view(f, &viewed)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawQuery {
    version_id: Option<i64>,
}

async fn raw(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Query(q): Query<RawQuery>,
) -> Result<Response> {
    let p = project(&a, &id, false).await?;
    let m = readable(&a, &p, iid).await?;
    let (version, _, base) = compared(&a, m.id, q.version_id, None).await?;
    let project_id = p.id;
    let patch = storage::run(move || {
        let root = storage::root(project_id)?;
        git_diff::raw_patch(&root, &base, &version.head_sha, &[], MAX_PATCH).map_err(git_error)
    })
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CONTENT_DISPOSITION, "inline"),
        ],
        patch,
    )
        .into_response())
}

async fn files_viewed(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Json(input): Json<api::FilesViewed>,
) -> Result<Status> {
    let p = project(&a, &id, false).await?;
    let m = readable(&a, &p, iid).await?;
    if input.files.is_empty()
        || input.files.len() > 100
        || !input
            .files
            .iter()
            .all(|f| bigit_git::tree_path_valid(&f.path))
    {
        return Err(BAD);
    }
    let (project_id, base, head) = (p.id, m.base_sha.clone(), m.head_sha.clone());
    let stats = storage::run(move || {
        let root = storage::root(project_id)?;
        git_diff::diff_stats(&root, &base, &head, DiffLimits::default().max_files)
            .map_err(git_error)
    })
    .await?;
    let blobs: HashMap<&str, &str> = stats
        .files
        .iter()
        .map(|f| (f.new_path.as_str(), f.new_id.as_str()))
        .collect();
    let mut paths = Vec::with_capacity(input.files.len());
    let mut values = Vec::with_capacity(input.files.len());
    for f in &input.files {
        let blob = blobs.get(f.path.as_str()).ok_or(BAD)?;
        if paths.contains(&f.path) {
            return Err(BAD);
        }
        paths.push(f.path.clone());
        values.push(f.viewed.then(|| (*blob).to_owned()));
    }
    db::set_viewed(&a.pool, m.id, a.viewer, &m.head_sha, &paths, &values)
        .await
        .map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

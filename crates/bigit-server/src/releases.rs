//! Releases (REPO-10): one release per tag with a Markdown description, asset links,
//! source archives and milestones.
//!
//! Releases expose tags and commits, so reading them needs repository access (Reporter+,
//! or any signed-in user on an internal project). Developers+ create, edit and delete
//! releases; on a protected tag the caller also needs the tag's push access level. A
//! missing tag is created from `ref` through the same policy as a pushed tag.
use crate::{
    issues::{self, Users, internal, page_size, paged},
    markdown::{self, Context},
    namespaces::{Authorized, Bucket},
    refs::{self, storage},
};
use axum::{
    Json,
    extract::{OriginalUri, Path, Query},
    http::StatusCode as Status,
    response::Response,
};
use bigit_core::refs::{self as names, ZERO};
use bigit_db::{namespaces::Project, releases as db};
use bigit_server::{content_api as api, repository::RefUpdate};
use serde::Deserialize;
use std::collections::HashMap;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, Status>;
const BAD: Status = Status::BAD_REQUEST;
const HIDDEN: Status = Status::NOT_FOUND;
const DENIED: Status = Status::FORBIDDEN;
const CONFLICT: Status = Status::CONFLICT;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;
/// Most asset links per release.
const MAX_LINKS: usize = 50;

pub fn register(mut app: axum::Router) -> axum::Router {
    app = api::releases(app, list);
    app = api::latest_release(app, latest);
    app = api::release(app, show);
    app = api::create_release(app, create);
    app = api::update_release(app, update);
    app = api::delete_release(app, remove);
    app = api::release_links(app, links);
    app = api::create_release_link(app, create_link);
    app = api::update_release_link(app, update_link);
    api::delete_release_link(app, delete_link)
}

/// Developer+ and, on a protected tag, the tag's push access level.
async fn writable(a: &Authorized, id: &str, tag: &str) -> Result<Project> {
    let p = a.repository(id, 30).await?;
    let rules = bigit_db::git::rules(&a.pool, p.id, 0, None)
        .await
        .map_err(internal)?;
    let denied = rules
        .iter()
        .filter(|r| r.kind == "tag" && names::matches(&r.pattern, tag))
        .any(|r| r.push_access_level == 0 || p.level < r.push_access_level);
    if denied {
        return Err(DENIED);
    }
    Ok(p)
}

fn tag_name(tag: &str) -> Result<&str> {
    if names::valid(tag, false) && tag.len() <= 255 {
        Ok(tag)
    } else {
        Err(BAD)
    }
}

fn title(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 255 || name.chars().any(char::is_control) {
        return Err(BAD);
    }
    Ok(name)
}

fn description(text: &str) -> Result<&str> {
    if text.len() > 1024 * 1024 {
        return Err(Status::PAYLOAD_TOO_LARGE);
    }
    Ok(text)
}

fn timestamp(value: &str) -> Result<String> {
    let t = OffsetDateTime::parse(value, &Rfc3339).map_err(|_| BAD)?;
    t.format(&Rfc3339).map_err(|_| BAD)
}

/// Asset links: absolute `http(s)` URLs without credentials, whitespace or controls.
fn link_url(url: &str) -> Result<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or(BAD)?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if url.len() > 2048
        || host.is_empty()
        || host.contains('@')
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(BAD);
    }
    Ok(url)
}

fn link_type(value: Option<&str>) -> Result<&str> {
    match value.unwrap_or("other") {
        t @ ("other" | "runbook" | "image" | "package") => Ok(t),
        _ => Err(BAD),
    }
}

fn link_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 255 || name.chars().any(char::is_control) {
        return Err(BAD);
    }
    Ok(name)
}

async fn milestone_ids(a: &Authorized, project: i64, titles: &[String]) -> Result<Vec<i64>> {
    let mut titles = titles.to_vec();
    titles.sort();
    titles.dedup();
    if titles.len() > 20 {
        return Err(BAD);
    }
    let ids = db::milestones_by_title(&a.pool, project, &titles)
        .await
        .map_err(internal)?;
    if ids.len() != titles.len() {
        return Err(BAD);
    }
    Ok(ids)
}

async fn views(a: &Authorized, p: &Project, rows: Vec<db::Release>) -> Result<Vec<api::Release>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let (links, milestones) =
        tokio::try_join!(db::links(&a.pool, &ids), db::milestones(&a.pool, &ids))
            .map_err(internal)?;
    let milestone_ids: Vec<i64> = milestones.iter().map(|m| m.milestone_id).collect();
    let refs = issues::milestones::refs(&a.pool, &milestone_ids)
        .await
        .map_err(internal)?;
    let users = Users::load(&a.pool, rows.iter().filter_map(|r| r.author_id).collect()).await?;
    let html = markdown::render(
        &a.pool,
        &Context {
            viewer: a.viewer,
            project: Some((p.id, &p.full_path)),
        },
        rows.iter().map(|r| r.description_md.clone()).collect(),
    )
    .await?;
    let mut link_map: HashMap<i64, Vec<api::ReleaseLink>> = HashMap::new();
    for l in links {
        link_map.entry(l.release_id).or_default().push(link_json(l));
    }
    let mut milestone_map: HashMap<i64, Vec<_>> = HashMap::new();
    for m in milestones {
        if let Some(r) = refs.get(&m.milestone_id) {
            milestone_map
                .entry(m.release_id)
                .or_default()
                .push(r.clone());
        }
    }
    rows.into_iter()
        .zip(html)
        .map(|(r, description_html)| {
            let links = link_map.remove(&r.id).unwrap_or_default();
            let encoded = url_component(&r.tag);
            let sources = ["zip", "tar.gz"]
                .into_iter()
                .map(|format| api::ReleaseSource {
                    format: format.into(),
                    url: format!(
                        "/api/v1/projects/{}/repository/archive.{format}?sha={encoded}",
                        p.id
                    ),
                })
                .collect::<Vec<_>>();
            Ok(api::Release {
                author: r.author_id.map(|id| users.get(id)).transpose()?,
                assets: api::ReleaseAssets {
                    count: (sources.len() + links.len()) as i64,
                    sources,
                    links,
                },
                milestones: milestone_map.remove(&r.id).unwrap_or_default(),
                tag_name: r.tag,
                name: r.name,
                description: r.description_md,
                description_html,
                created_at: r.created_at,
                released_at: r.released_at,
                upcoming_release: r.upcoming,
                commit_id: r.commit_sha,
            })
        })
        .collect()
}

/// Percent-encode a tag for a query value.
fn url_component(value: &str) -> String {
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

fn link_json(l: db::Link) -> api::ReleaseLink {
    api::ReleaseLink {
        id: l.id,
        name: l.name,
        url: l.url,
        link_type: l.link_type,
    }
}

async fn one(a: &Authorized, p: &Project, row: db::Release) -> Result<Json<api::Release>> {
    views(a, p, vec![row]).await?.pop().map(Json).ok_or(ERROR)
}

async fn find(a: &Authorized, p: &Project, tag: &str) -> Result<db::Release> {
    db::get(&a.pool, p.id, tag)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    cursor: Option<String>,
    per_page: Option<i64>,
}

async fn list(
    a: Authorized,
    Path(id): Path<String>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = a.repository(&id, 20).await?;
    let size = page_size(page.per_page)?;
    let after = page
        .cursor
        .as_deref()
        .map(|c| {
            let (key, id) = c.split_once('-').ok_or(BAD)?;
            let key = key.parse::<i64>().map_err(|_| BAD)?;
            let id = id.parse::<i64>().ok().filter(|v| *v > 0).ok_or(BAD)?;
            Ok::<_, Status>((key, id))
        })
        .transpose()?;
    let rows = db::list(&a.pool, p.id, after, size + 1)
        .await
        .map_err(internal)?;
    let keys: HashMap<String, String> = rows
        .iter()
        .map(|r| (r.tag.clone(), format!("{}-{}", r.key, r.id)))
        .collect();
    let items = views(&a, &p, rows).await?;
    paged(
        items,
        size,
        |r| keys.get(&r.tag_name).cloned().unwrap_or_default(),
        &uri,
    )
}

async fn latest(a: Authorized, Path(id): Path<String>) -> Result<Json<api::Release>> {
    let p = a.repository(&id, 20).await?;
    let row = db::latest(&a.pool, p.id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    one(&a, &p, row).await
}

async fn show(
    a: Authorized,
    Path((id, tag)): Path<(String, String)>,
) -> Result<Json<api::Release>> {
    let p = a.repository(&id, 20).await?;
    let row = find(&a, &p, &tag).await?;
    one(&a, &p, row).await
}

async fn create(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::CreateRelease>,
) -> Result<Json<api::Release>> {
    let tag = tag_name(&input.tag_name)?.to_owned();
    let p = writable(&a, &id, &tag).await?;
    let name = title(input.name.as_deref().unwrap_or(&tag))?.to_owned();
    let text = description(input.description.as_deref().unwrap_or_default())?.to_owned();
    let released_at = input.released_at.as_deref().map(timestamp).transpose()?;
    let new_links = input.assets.map(|a| a.links).unwrap_or_default();
    if new_links.len() > MAX_LINKS {
        return Err(BAD);
    }
    let checked: Vec<(String, String, String)> = new_links
        .iter()
        .map(|l| {
            Ok((
                link_name(&l.name)?.to_owned(),
                link_url(&l.url)?.to_owned(),
                link_type(l.link_type.as_deref())?.to_owned(),
            ))
        })
        .collect::<Result<_>>()?;
    let milestones =
        milestone_ids(&a, p.id, input.milestones.as_deref().unwrap_or_default()).await?;
    if db::get(&a.pool, p.id, &tag)
        .await
        .map_err(internal)?
        .is_some()
    {
        return Err(CONFLICT);
    }
    a.limit(Bucket::Commit).await?;
    // The tag's commit, creating the tag from `ref` when it does not exist.
    let project_id = p.id;
    let full = format!("refs/tags/{tag}");
    let existing = {
        let full = full.clone();
        match storage::run(move || storage::resolve(project_id, &full)).await {
            Ok(sha) => Some(sha),
            Err(HIDDEN) => None,
            Err(e) => return Err(e),
        }
    };
    let commit_sha = match existing {
        Some(sha) => sha,
        None => {
            let reference = input.reference.ok_or(BAD)?;
            if !names::oid(&reference) && !names::valid(&reference, false) {
                return Err(BAD);
            }
            let target = match storage::run(move || storage::resolve(project_id, &reference)).await
            {
                Err(HIDDEN) => return Err(BAD),
                result => result?,
            };
            refs::edit(
                &a,
                project_id,
                RefUpdate {
                    ref_name: full,
                    old_sha: ZERO.into(),
                    new_sha: target.clone(),
                },
            )
            .await?;
            target
        }
    };
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let release = db::create(
        &mut tx,
        &db::NewRelease {
            project_id,
            tag: &tag,
            name: &name,
            description: &text,
            author_id: a.viewer,
            commit_sha: &commit_sha,
            released_at: released_at.as_deref(),
        },
    )
    .await
    .map_err(internal)?
    .ok_or(CONFLICT)?;
    db::set_milestones(&mut tx, release, &milestones)
        .await
        .map_err(internal)?;
    for (name, url, kind) in &checked {
        db::add_link(&mut tx, release, name, url, kind)
            .await
            .map_err(internal)?
            .ok_or(BAD)?;
    }
    tx.commit().await.map_err(internal)?;
    let row = find(&a, &p, &tag).await?;
    one(&a, &p, row).await
}

async fn update(
    a: Authorized,
    Path((id, tag)): Path<(String, String)>,
    Json(input): Json<api::UpdateRelease>,
) -> Result<Json<api::Release>> {
    let p = a.repository(&id, 20).await?;
    let row = find(&a, &p, &tag).await?;
    let p = writable(&a, &id, &tag).await?;
    let name = input.name.as_deref().map(title).transpose()?;
    let text = input.description.as_deref().map(description).transpose()?;
    let released_at = input.released_at.as_deref().map(timestamp).transpose()?;
    let milestones = match &input.milestones {
        Some(titles) => Some(milestone_ids(&a, p.id, titles).await?),
        None => None,
    };
    if name.is_none() && text.is_none() && released_at.is_none() && milestones.is_none() {
        return Err(BAD);
    }
    let mut tx = a.pool.begin().await.map_err(internal)?;
    db::update(&mut tx, row.id, name, text, released_at.as_deref())
        .await
        .map_err(internal)?;
    if let Some(ids) = milestones {
        db::set_milestones(&mut tx, row.id, &ids)
            .await
            .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    let row = find(&a, &p, &tag).await?;
    one(&a, &p, row).await
}

async fn remove(a: Authorized, Path((id, tag)): Path<(String, String)>) -> Result<Status> {
    let p = a.repository(&id, 20).await?;
    let row = find(&a, &p, &tag).await?;
    writable(&a, &id, &tag).await?;
    db::delete(&a.pool, row.id).await.map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

async fn links(
    a: Authorized,
    Path((id, tag)): Path<(String, String)>,
) -> Result<Json<Vec<api::ReleaseLink>>> {
    let p = a.repository(&id, 20).await?;
    let row = find(&a, &p, &tag).await?;
    let links = db::links(&a.pool, &[row.id]).await.map_err(internal)?;
    Ok(Json(links.into_iter().map(link_json).collect()))
}

async fn create_link(
    a: Authorized,
    Path((id, tag)): Path<(String, String)>,
    Json(input): Json<api::NewReleaseLink>,
) -> Result<Json<api::ReleaseLink>> {
    let p = a.repository(&id, 20).await?;
    let row = find(&a, &p, &tag).await?;
    writable(&a, &id, &tag).await?;
    let (name, url, kind) = (
        link_name(&input.name)?,
        link_url(&input.url)?,
        link_type(input.link_type.as_deref())?,
    );
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let count = db::links(&a.pool, &[row.id]).await.map_err(internal)?.len();
    if count >= MAX_LINKS {
        return Err(BAD);
    }
    let link = db::add_link(&mut tx, row.id, name, url, kind)
        .await
        .map_err(internal)?
        .ok_or(CONFLICT)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(link_json(link)))
}

async fn update_link(
    a: Authorized,
    Path((id, tag, link)): Path<(String, String, i64)>,
    Json(input): Json<api::UpdateReleaseLink>,
) -> Result<Json<api::ReleaseLink>> {
    let p = a.repository(&id, 20).await?;
    let row = find(&a, &p, &tag).await?;
    db::link(&a.pool, row.id, link)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    writable(&a, &id, &tag).await?;
    let name = input.name.as_deref().map(link_name).transpose()?;
    let url = input.url.as_deref().map(link_url).transpose()?;
    let kind = input
        .link_type
        .as_deref()
        .map(|t| link_type(Some(t)))
        .transpose()?;
    if name.is_none() && url.is_none() && kind.is_none() {
        return Err(BAD);
    }
    match db::update_link(&a.pool, row.id, link, name, url, kind).await {
        Ok(Some(l)) => Ok(Json(link_json(l))),
        Ok(None) => Err(HIDDEN),
        Err(e) if bigit_db::namespaces::is_conflict(&e) => Err(CONFLICT),
        Err(_) => Err(ERROR),
    }
}

async fn delete_link(
    a: Authorized,
    Path((id, tag, link)): Path<(String, String, i64)>,
) -> Result<Status> {
    let p = a.repository(&id, 20).await?;
    let row = find(&a, &p, &tag).await?;
    db::link(&a.pool, row.id, link)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    writable(&a, &id, &tag).await?;
    if !db::delete_link(&a.pool, row.id, link)
        .await
        .map_err(internal)?
    {
        return Err(HIDDEN);
    }
    Ok(Status::NO_CONTENT)
}

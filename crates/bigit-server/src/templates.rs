//! Description templates (ISS-6): Markdown files in `.bigit/issue_templates/` and
//! `.bigit/merge_request_templates/` (GitLab's `.gitlab/…` directories are read too; a
//! `.bigit` template wins over a `.gitlab` one with the same name) on the default branch.
//!
//! Issue templates are readable by anyone who can read the project's issues, merge request
//! templates by those who can read the repository. Templates are cached per project and
//! default-branch head, so a push invalidates them without bookkeeping.
use crate::{issues, namespaces::Authorized, refs::storage};
use axum::{Json, extract::Path, http::StatusCode as Status};
use bigit_db::namespaces as ns;
use bigit_git::read::{self, Reader};
use bigit_server::content_api as api;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, Status>;
const HIDDEN: Status = Status::NOT_FOUND;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;

/// Most templates listed per kind.
const MAX_TEMPLATES: usize = 100;
/// Largest template file; bigger files are skipped.
const MAX_SIZE: u64 = 64 * 1024;
/// Cached template sets (project, kind, head) before the cache is cleared.
const MAX_CACHED: usize = 512;

pub fn register(mut app: axum::Router) -> axum::Router {
    app = api::templates(app, list);
    api::template(app, show)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Issues,
    MergeRequests,
}

impl Kind {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "issues" => Ok(Self::Issues),
            "merge_requests" => Ok(Self::MergeRequests),
            _ => Err(HIDDEN),
        }
    }
    fn directories(self) -> [&'static str; 2] {
        match self {
            Self::Issues => [".bigit/issue_templates", ".gitlab/issue_templates"],
            Self::MergeRequests => [
                ".bigit/merge_request_templates",
                ".gitlab/merge_request_templates",
            ],
        }
    }
}

type Set = Arc<Vec<(String, String)>>;
type Cache = Mutex<HashMap<(i64, Kind, String), Set>>;

fn cache() -> &'static Cache {
    static CACHE: std::sync::OnceLock<Cache> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Read every template of `kind` at the default branch head, sorted by name.
fn load(root: &std::path::Path, branch: &str, kind: Kind) -> Result<Option<(String, Set)>> {
    let reader = Reader::open(root).map_err(|_| ERROR)?;
    let head = match reader.resolve(branch) {
        Ok(head) => head,
        Err(read::Error::Missing) => return Ok(None),
        Err(_) => return Err(ERROR),
    };
    let key = head.to_string();
    let mut found: Vec<(String, String)> = Vec::new();
    for dir in kind.directories() {
        let entries = match reader.entries(head, dir, false, 0, MAX_TEMPLATES * 4) {
            Ok(entries) => entries,
            Err(read::Error::Missing) => continue,
            Err(_) => return Err(ERROR),
        };
        for e in entries {
            let Some(name) = e.name.strip_suffix(".md") else {
                continue;
            };
            if e.kind != "blob"
                || name.is_empty()
                || found.iter().any(|(n, _)| n == name)
                || found.len() >= MAX_TEMPLATES
            {
                continue;
            }
            let file = reader.file(head, &e.path, MAX_SIZE).map_err(|_| ERROR)?;
            let Some(content) = file.content.and_then(|c| String::from_utf8(c).ok()) else {
                continue;
            };
            found.push((name.to_owned(), content));
        }
    }
    found.sort_by(|a, b| {
        a.0.to_lowercase()
            .cmp(&b.0.to_lowercase())
            .then(a.0.cmp(&b.0))
    });
    Ok(Some((key, Arc::new(found))))
}

async fn templates(a: &Authorized, id: &str, kind: &str) -> Result<Set> {
    let kind = Kind::parse(kind)?;
    let project_id = match kind {
        Kind::Issues => issues::project(a, id, false, true).await?.id,
        Kind::MergeRequests => a.repository(id, 20).await?.id,
    };
    let project = ns::project(&a.pool, a.viewer, ns::Lookup::Id(project_id))
        .await
        .map_err(|_| ERROR)?
        .ok_or(HIDDEN)?;
    let branch = project.default_branch;
    // Resolve the head first so the cache key always reflects the current branch.
    let head = {
        let branch = branch.clone();
        storage::run(move || {
            let root = storage::root(project_id)?;
            let reader = Reader::open(&root).map_err(|_| ERROR)?;
            match reader.resolve(&branch) {
                Ok(head) => Ok(Some(head.to_string())),
                Err(read::Error::Missing) => Ok(None),
                Err(_) => Err(ERROR),
            }
        })
        .await?
    };
    let Some(head) = head else {
        return Ok(Arc::new(Vec::new()));
    };
    if let Some(set) = cache()
        .lock()
        .map_err(|_| ERROR)?
        .get(&(project_id, kind, head.clone()))
    {
        return Ok(set.clone());
    }
    let loaded = storage::run(move || {
        let root = storage::root(project_id)?;
        load(&root, &branch, kind)
    })
    .await?;
    let Some((key, set)) = loaded else {
        return Ok(Arc::new(Vec::new()));
    };
    let mut cache = cache().lock().map_err(|_| ERROR)?;
    if cache.len() >= MAX_CACHED {
        cache.clear();
    }
    cache.insert((project_id, kind, key), set.clone());
    Ok(set)
}

async fn list(
    a: Authorized,
    Path((id, kind)): Path<(String, String)>,
) -> Result<Json<Vec<api::TemplateEntry>>> {
    let set = templates(&a, &id, &kind).await?;
    Ok(Json(
        set.iter()
            .map(|(name, _)| api::TemplateEntry {
                key: name.clone(),
                name: name.clone(),
            })
            .collect(),
    ))
}

async fn show(
    a: Authorized,
    Path((id, kind, name)): Path<(String, String, String)>,
) -> Result<Json<api::Template>> {
    let set = templates(&a, &id, &kind).await?;
    set.iter()
        .find(|(n, _)| *n == name)
        .map(|(name, content)| {
            Json(api::Template {
                name: name.clone(),
                content: content.clone(),
            })
        })
        .ok_or(HIDDEN)
}

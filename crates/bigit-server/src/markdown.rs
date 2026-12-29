//! The single place where stored Markdown becomes HTML for API responses (`*_html`) and
//! where Markdown is scanned for mentions, references and closing keywords.
//!
//! Rendering is two-phase: `bigit_markdown::extract` collects reference candidates from
//! every document of a response, the candidates are resolved for the viewer with one
//! set-based query per kind (issues, merge requests, users) plus bounded repository
//! lookups for full commit SHAs, and `bigit_markdown::render_markdown` links only what
//! resolved. Anything that does not exist or that the viewer may not read stays plain
//! text. Parsing and rendering run off the async runtime.
use axum::http::StatusCode;
use bigit_db::{PgPool, references as db};
use bigit_markdown::{Extracted, Reference, RenderOptions, ResolvedLink};
use std::collections::{HashMap, HashSet};

type Result<T> = std::result::Result<T, StatusCode>;
const ERROR: StatusCode = StatusCode::INTERNAL_SERVER_ERROR;

/// Commit references resolved per response (each needs a repository lookup).
const MAX_COMMITS: usize = 20;

/// Who reads the Markdown and which project relative references (`#1`, `!2`, uploads)
/// belong to. Group milestones have no project.
#[derive(Clone, Copy)]
pub(crate) struct Context<'a> {
    pub viewer: i64,
    pub project: Option<(i64, &'a str)>,
}

/// Parse every document once; documents over the parser limits yield `None`.
async fn extract_all(documents: Vec<String>) -> Result<(Vec<String>, Vec<Option<Extracted>>)> {
    tokio::task::spawn_blocking(move || {
        let found = documents
            .iter()
            .map(|d| {
                if d.is_empty() {
                    None
                } else {
                    bigit_markdown::extract(d).ok()
                }
            })
            .collect();
        (documents, found)
    })
    .await
    .map_err(|_| ERROR)
}

fn key(project: &Option<String>) -> String {
    project.clone().unwrap_or_default()
}

/// Resolve the candidates for `ctx.viewer`.
async fn resolve(
    pool: &PgPool,
    ctx: &Context<'_>,
    candidates: &HashSet<Reference>,
) -> Result<HashMap<Reference, ResolvedLink>> {
    let project_id = ctx.project.map(|(id, _)| id);
    let (mut issue_paths, mut issue_iids) = (Vec::new(), Vec::new());
    let (mut mr_paths, mut mr_iids) = (Vec::new(), Vec::new());
    let mut users = Vec::new();
    let mut commits: Vec<(String, String)> = Vec::new();
    for r in candidates {
        match r {
            Reference::Issue { project, iid } if project.is_some() || project_id.is_some() => {
                issue_paths.push(key(project));
                issue_iids.push(*iid);
            }
            Reference::MergeRequest { project, iid }
                if project.is_some() || project_id.is_some() =>
            {
                mr_paths.push(key(project));
                mr_iids.push(*iid);
            }
            Reference::Mention { username } => users.push(username.clone()),
            Reference::Commit { project, sha }
                if sha.len() == 40
                    && (project.is_some() || project_id.is_some())
                    && commits.len() < MAX_COMMITS =>
            {
                commits.push((key(project), sha.clone()));
            }
            _ => {}
        }
    }
    let mut commit_paths: Vec<String> = commits.iter().map(|(p, _)| p.clone()).collect();
    commit_paths.sort_unstable();
    commit_paths.dedup();
    let (issues, mrs, people, repositories) = tokio::try_join!(
        async {
            if issue_iids.is_empty() {
                return Ok(Vec::new());
            }
            db::issues(pool, ctx.viewer, project_id, &issue_paths, &issue_iids).await
        },
        async {
            if mr_iids.is_empty() {
                return Ok(Vec::new());
            }
            db::merge_requests(pool, ctx.viewer, project_id, &mr_paths, &mr_iids).await
        },
        async {
            if users.is_empty() {
                return Ok(Vec::new());
            }
            db::users(pool, &users).await
        },
        async {
            if commit_paths.is_empty() {
                return Ok(Vec::new());
            }
            db::repositories(pool, ctx.viewer, project_id, &commit_paths).await
        },
    )
    .map_err(|_| ERROR)?;
    let project_of = |path: String| (!path.is_empty()).then_some(path);
    let mut links = HashMap::new();
    for i in issues {
        links.insert(
            Reference::Issue {
                project: project_of(i.path),
                iid: i.iid,
            },
            ResolvedLink {
                href: format!("/{}/-/issues/{}", i.full_path, i.iid),
                title: Some(i.title),
            },
        );
    }
    for m in mrs {
        links.insert(
            Reference::MergeRequest {
                project: project_of(m.path),
                iid: m.iid,
            },
            ResolvedLink {
                href: format!("/{}/-/merge_requests/{}", m.full_path, m.iid),
                title: Some(m.title),
            },
        );
    }
    for u in people {
        links.insert(
            Reference::Mention {
                username: u.username.clone(),
            },
            ResolvedLink {
                href: format!("/{}", u.username),
                title: Some(u.name),
            },
        );
    }
    if !repositories.is_empty() {
        let readable: HashMap<String, (i64, String)> = repositories
            .into_iter()
            .map(|r| (r.path, (r.id, r.full_path)))
            .collect();
        let wanted: Vec<(String, i64, String, String)> = commits
            .into_iter()
            .filter_map(|(path, sha)| {
                let (id, full) = readable.get(&path)?.clone();
                Some((path, id, full, sha))
            })
            .collect();
        let found = crate::refs::storage::run(move || {
            let mut found = Vec::new();
            for (path, id, full, sha) in wanted {
                let Ok(root) = crate::refs::storage::root(id) else {
                    continue;
                };
                let Ok(reader) = bigit_git::read::Reader::open(&root) else {
                    continue;
                };
                if reader.resolve(&sha).is_ok() {
                    found.push((path, full, sha));
                }
            }
            Ok(found)
        })
        .await?;
        for (path, full, sha) in found {
            let href = format!("/{full}/-/commit/{sha}");
            links.insert(
                Reference::Commit {
                    project: project_of(path),
                    sha,
                },
                ResolvedLink { href, title: None },
            );
        }
    }
    Ok(links)
}

/// Render a batch of Markdown documents to sanitized HTML, in order, linking only the
/// references `ctx.viewer` can read.
pub(crate) async fn render(
    pool: &PgPool,
    ctx: &Context<'_>,
    documents: Vec<String>,
) -> Result<Vec<String>> {
    render_with(pool, ctx, documents, None).await
}

/// Where a wiki page's links point (see [`bigit_markdown::WikiLinks`]).
pub(crate) struct Wiki {
    /// Root-relative URL of the wiki's pages.
    pub pages: String,
    /// Root-relative URL serving the wiki's `uploads/<secret>/<name>` attachments.
    pub files: String,
    /// The page's directory.
    pub directory: String,
}

/// Render wiki pages: references resolve like in the project, `[[…]]` and relative
/// links point at wiki pages and attachments load from the wiki.
pub(crate) async fn render_wiki(
    pool: &PgPool,
    ctx: &Context<'_>,
    documents: Vec<String>,
    wiki: Wiki,
) -> Result<Vec<String>> {
    render_with(pool, ctx, documents, Some(wiki)).await
}

async fn render_with(
    pool: &PgPool,
    ctx: &Context<'_>,
    documents: Vec<String>,
    wiki: Option<Wiki>,
) -> Result<Vec<String>> {
    if documents.iter().all(String::is_empty) {
        return Ok(vec![String::new(); documents.len()]);
    }
    let (documents, extracted) = extract_all(documents).await?;
    let candidates: HashSet<Reference> = extracted
        .iter()
        .flatten()
        .flat_map(|e| e.references.iter().cloned())
        .take(bigit_markdown::MAX_REFERENCE_LINKS)
        .collect();
    let links = if candidates.is_empty() {
        HashMap::new()
    } else {
        resolve(pool, ctx, &candidates).await?
    };
    let upload_base = match &wiki {
        Some(w) => Some(w.files.clone()),
        None => ctx.project.map(|(id, _)| format!("/-/uploads/{id}")),
    };
    tokio::task::spawn_blocking(move || {
        let options = RenderOptions {
            upload_base: upload_base.as_deref(),
            heading_anchors: true,
            wiki: wiki.as_ref().map(|w| bigit_markdown::WikiLinks {
                pages: &w.pages,
                directory: &w.directory,
            }),
            repository: None,
            image_proxy: Some(crate::images::PROXY),
        };
        documents
            .iter()
            .zip(extracted)
            .map(|(d, parsed)| {
                if d.is_empty() {
                    return String::new();
                }
                if parsed.is_none() {
                    return bigit_markdown::plain_fallback(d);
                }
                bigit_markdown::render_markdown(d, &options, &links)
                    .map(|r| r.html)
                    .unwrap_or_else(|_| bigit_markdown::plain_fallback(d))
            })
            .collect()
    })
    .await
    .map_err(|_| ERROR)
}

/// What a text mentions and references, for to-dos, cross-references and closing.
#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct Mentions {
    /// Lowercase usernames.
    pub users: Vec<String>,
    /// Lowercase usernames that open the text (GitLab's "directly addressed").
    pub direct: Vec<String>,
    /// `(project path or "", iid)`.
    pub issues: Vec<(String, i64)>,
    pub merge_requests: Vec<(String, i64)>,
    /// Issues after a closing keyword.
    pub closes: Vec<(String, i64)>,
}

/// Cap per kind so one text cannot fan out into unbounded work.
const MAX_PER_KIND: usize = 50;

fn scan(text: &str) -> Mentions {
    let Ok(e) = bigit_markdown::extract(text) else {
        return Mentions::default();
    };
    let mut m = Mentions::default();
    for r in &e.references {
        match r {
            Reference::Issue { project, iid } if m.issues.len() < MAX_PER_KIND => {
                m.issues.push((key(project), *iid))
            }
            Reference::MergeRequest { project, iid } if m.merge_requests.len() < MAX_PER_KIND => {
                m.merge_requests.push((key(project), *iid))
            }
            _ => {}
        }
    }
    m.users = e.mentions.into_iter().take(MAX_PER_KIND).collect();
    m.direct = bigit_core::references::directly_addressed(text)
        .into_iter()
        .filter(|u| m.users.contains(u))
        .collect();
    m.closes = e
        .closes
        .iter()
        .filter_map(|r| match r {
            Reference::Issue { project, iid } => Some((key(project), *iid)),
            _ => None,
        })
        .take(MAX_PER_KIND)
        .collect();
    m
}

/// Scan texts off the runtime.
pub(crate) async fn mentions(texts: Vec<String>) -> Result<Vec<Mentions>> {
    tokio::task::spawn_blocking(move || texts.iter().map(|t| scan(t)).collect())
        .await
        .map_err(|_| ERROR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_mentions_references_and_closing_keywords() {
        let m = scan("@Alice, @bob see #1, g/p#2 and !3.\n\nCloses #4\n\n`@code #9`");
        assert_eq!(m.users, ["alice", "bob"]);
        assert_eq!(m.direct, ["alice", "bob"]);
        assert!(m.issues.contains(&(String::new(), 1)));
        assert!(m.issues.contains(&("g/p".into(), 2)));
        assert!(!m.issues.iter().any(|(_, iid)| *iid == 9));
        assert_eq!(m.merge_requests, [(String::new(), 3)]);
        assert_eq!(m.closes, [(String::new(), 4)]);
        assert!(scan("").users.is_empty());
    }
}

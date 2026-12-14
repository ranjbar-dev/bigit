//! HTTP contract for project wikis (WIKI-1): Markdown pages in the project's wiki
//! repository, their history and diffs, and attachments. Field names follow GitLab's
//! wikis API; slugs in paths are URL-encoded (`docs%2FHow-to`).
use crate::repository::Commit;
use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, post, put},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

/// A page in the wiki's page list.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WikiPageEntry {
    /// The page path without `.md`: title segments with spaces as hyphens.
    pub slug: String,
    pub title: String,
    /// Always `markdown`.
    pub format: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WikiPage {
    pub slug: String,
    pub title: String,
    pub format: String,
    pub content: String,
    /// With `render_html=true`: sanitized HTML where `[[Page]]` and relative links point at
    /// wiki pages.
    pub rendered_html: Option<String>,
    /// The newest commit that changed the page; send it back as `last_commit_sha` when
    /// updating to detect concurrent edits.
    pub last_commit_sha: String,
}

/// `POST /projects/:id/wikis`.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateWikiPage {
    /// The title; `/` creates directories (`docs/How to` → slug `docs/How-to`).
    pub title: String,
    pub content: String,
    /// `markdown` (the only format).
    pub format: Option<String>,
    /// Commit message; defaults to `Create page: <slug>`.
    pub message: Option<String>,
}

/// `PUT /projects/:id/wikis/:slug`. A new `title` moves the page.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateWikiPage {
    pub title: Option<String>,
    pub content: Option<String>,
    pub format: Option<String>,
    pub message: Option<String>,
    /// The `last_commit_sha` the editor loaded; a newer change is a 409.
    pub last_commit_sha: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WikiDiff {
    pub from: String,
    pub to: String,
    /// Unified diff of the page between the two commits.
    pub diff: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WikiAttachmentLink {
    /// Relative to the wiki (`uploads/<secret>/<name>`), usable in any page.
    pub url: String,
    pub markdown: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WikiAttachment {
    pub file_name: String,
    pub file_path: String,
    pub branch: String,
    pub link: WikiAttachmentLink,
}

macro_rules! endpoint {
    ($name:ident,$method:ident,$path:literal,$($spec:tt)*)=>{
        #[utoipa::path($method,path=$path,$($spec)*)]
        pub fn $name<H,T>(router:Router,handler:H)->Router
        where H:Handler<T,()>,T:'static {
            router.route($path,$method(handler))
        }
    }
}

endpoint!(
    wiki_pages,
    get,
    "/api/v1/projects/{id}/wikis",
    params(("id" = String, Path)),
    responses(
        (
            status = 200,
            body = [WikiPageEntry],
            description = "Every page, sorted by slug (the sidebar page excluded)"
        ),
        (status = 401, description = "Authentication required"),
        (
            status = 404,
            description = "Not found or the wiki is disabled"
        )
    )
);
endpoint!(
    create_wiki_page,
    post,
    "/api/v1/projects/{id}/wikis",
    params(("id" = String, Path)),
    request_body = CreateWikiPage,
    responses(
        (status = 200, body = WikiPage),
        (
            status = 400,
            description = "Invalid title, format or content"
        ),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Developer+ required"),
        (
            status = 404,
            description = "Not found or the wiki is disabled"
        ),
        (
            status = 409,
            description = "The page exists or the wiki changed concurrently; archived project"
        ),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    wiki_page,
    get,
    "/api/v1/projects/{id}/wikis/{slug}",
    params(
        ("id" = String, Path),
        ("slug" = String, Path, description = "URL-encoded slug"),
        ("version" = Option<String>, Query, description = "A commit SHA of the wiki"),
        ("render_html" = Option<bool>, Query)
    ),
    responses(
        (status = 200, body = WikiPage),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    update_wiki_page,
    put,
    "/api/v1/projects/{id}/wikis/{slug}",
    params(("id" = String, Path), ("slug" = String, Path)),
    request_body = UpdateWikiPage,
    responses(
        (status = 200, body = WikiPage),
        (status = 400, description = "Invalid input or no changes"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Developer+ required"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Edited since last_commit_sha, the new title exists, or archived project"
        ),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    delete_wiki_page,
    delete,
    "/api/v1/projects/{id}/wikis/{slug}",
    params(("id" = String, Path), ("slug" = String, Path)),
    responses(
        (status = 204, description = "Deleted in a new wiki commit"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Developer+ required"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Concurrent change, or archived project"
        )
    )
);
endpoint!(
    wiki_page_history,
    get,
    "/api/v1/projects/{id}/wikis/{slug}/history",
    params(
        ("id" = String, Path),
        ("slug" = String, Path),
        ("cursor" = Option<String>, Query),
        ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)
    ),
    responses(
        (status = 200, body = [Commit], description = "Commits that changed the page, newest first"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    wiki_page_diff,
    get,
    "/api/v1/projects/{id}/wikis/{slug}/diff",
    params(
        ("id" = String, Path),
        ("slug" = String, Path),
        ("from" = String, Query, description = "Older commit SHA"),
        ("to" = Option<String>, Query, description = "Newer commit SHA; defaults to the current version")
    ),
    responses(
        (status = 200, body = WikiDiff),
        (status = 400, description = "Invalid SHA"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found"),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    create_wiki_attachment,
    post,
    "/api/v1/projects/{id}/wikis/attachments",
    params(("id" = String, Path), ("filename" = String, Query)),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses(
        (status = 200, body = WikiAttachment),
        (status = 400, description = "Empty file or invalid name"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Developer+ required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Concurrent change, or archived project"),
        (status = 413, description = "Larger than 10 MiB"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    wiki_attachment,
    get,
    "/api/v1/projects/{id}/wikis/uploads/{secret}/{filename}",
    params(("id" = String, Path), ("secret" = String, Path), ("filename" = String, Path)),
    responses(
        (status = 200, body = Vec<u8>, content_type = "application/octet-stream", description = "PNG, JPEG, GIF and WebP inline, everything else as an attachment; nosniff and a sandbox CSP"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);

#[derive(OpenApi)]
#[openapi(
    paths(
        wiki_pages,
        create_wiki_page,
        wiki_page,
        update_wiki_page,
        delete_wiki_page,
        wiki_page_history,
        wiki_page_diff,
        create_wiki_attachment,
        wiki_attachment
    ),
    components(schemas(
        WikiPageEntry,
        WikiPage,
        CreateWikiPage,
        UpdateWikiPage,
        WikiDiff,
        WikiAttachmentLink,
        WikiAttachment
    ))
)]
pub struct WikiApi;

//! HTTP contract for snippets (SNIP-1): personal and project snippets with up to ten
//! files, versioned in a Git repository per snippet. Field names follow GitLab's snippets
//! API. There is no public visibility (GRP-3): `private` or `internal`.
use crate::planning::UserRef;
use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, post, put},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SnippetFile {
    pub path: String,
    /// API URL of the file's raw content at the current version.
    pub raw_url: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Snippet {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub description_html: String,
    /// `private` or `internal`
    pub visibility: String,
    pub author: UserRef,
    /// `null` for personal snippets.
    pub project_id: Option<i64>,
    pub files: Vec<SnippetFile>,
    /// The current commit of the snippet repository.
    pub head_sha: Option<String>,
    /// Clone URL path relative to the instance (`/snippets/<id>.git` or
    /// `/<project>/snippets/<id>.git`).
    pub repository_path: String,
    /// HTTPS clone URL on the instance's external URL (GitLab's `http_url_to_repo`).
    pub http_url_to_repo: String,
    /// SSH clone URL (`git@<host>:<path>.git`, or `ssh://git@<host>:<port>/<path>.git`
    /// off port 22), like a project's `ssh_url_to_repo`.
    pub ssh_url_to_repo: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewSnippetFile {
    /// A file name (no directories), at most 255 bytes.
    pub file_path: String,
    pub content: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateSnippet {
    pub title: String,
    pub description: Option<String>,
    /// `private` (default) or `internal`.
    pub visibility: Option<String>,
    /// One to ten files.
    pub files: Vec<NewSnippetFile>,
}

/// A change to a snippet's files. `action`: `create`, `update`, `delete` or `move`.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SnippetFileAction {
    pub action: String,
    pub file_path: String,
    /// Source name of a `move`.
    pub previous_path: Option<String>,
    pub content: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateSnippet {
    pub title: Option<String>,
    pub description: Option<String>,
    pub visibility: Option<String>,
    pub files: Option<Vec<SnippetFileAction>>,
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
    snippets,
    get,
    "/api/v1/snippets",
    params(("cursor" = Option<i64>, Query), ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)),
    responses(
        (status = 200, body = [Snippet], description = "The caller's personal snippets, newest first"),
        (status = 401, description = "Authentication required")
    )
);
endpoint!(
    all_snippets,
    get,
    "/api/v1/snippets/all",
    params(("author_id" = Option<i64>, Query, description = "Only this person's snippets"), ("cursor" = Option<i64>, Query), ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)),
    responses(
        (status = 200, body = [Snippet], description = "Personal snippets the caller can read (their own and internal ones), newest first"),
        (status = 401, description = "Authentication required")
    )
);
endpoint!(
    create_snippet,
    post,
    "/api/v1/snippets",
    request_body = CreateSnippet,
    responses(
        (status = 200, body = Snippet),
        (
            status = 400,
            description = "Invalid title, visibility or files"
        ),
        (status = 401, description = "Authentication required"),
        (status = 413, description = "Too large"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    snippet,
    get,
    "/api/v1/snippets/{id}",
    params(("id" = i64, Path)),
    responses(
        (status = 200, body = Snippet),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    update_snippet,
    put,
    "/api/v1/snippets/{id}",
    params(("id" = i64, Path)),
    request_body = UpdateSnippet,
    responses(
        (status = 200, body = Snippet),
        (status = 400, description = "Invalid input or no changes"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Only the author edits a personal snippet"
        ),
        (status = 404, description = "Not found"),
        (status = 409, description = "Concurrent change"),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    delete_snippet,
    delete,
    "/api/v1/snippets/{id}",
    params(("id" = i64, Path)),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Only the author deletes a personal snippet"
        ),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    snippet_raw,
    get,
    "/api/v1/snippets/{id}/files/{ref}/{file_path}/raw",
    params(
        ("id" = i64, Path),
        ("ref" = String, Path, description = "main or a commit SHA"),
        ("file_path" = String, Path)
    ),
    responses(
        (
            status = 200,
            body = String,
            content_type = "text/plain",
            description = "UTF-8 text as text/plain; anything else as an application/octet-stream attachment; always nosniff with a sandbox CSP"
        ),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    project_snippets,
    get,
    "/api/v1/projects/{id}/snippets",
    params(("id" = String, Path), ("cursor" = Option<i64>, Query), ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)),
    responses(
        (status = 200, body = [Snippet]),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found or snippets disabled")
    )
);
endpoint!(
    create_project_snippet,
    post,
    "/api/v1/projects/{id}/snippets",
    params(("id" = String, Path)),
    request_body = CreateSnippet,
    responses(
        (status = 200, body = Snippet),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Reporter+ required"),
        (status = 404, description = "Not found or snippets disabled"),
        (status = 409, description = "Archived project"),
        (status = 413, description = "Too large"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    project_snippet,
    get,
    "/api/v1/projects/{id}/snippets/{snippet_id}",
    params(("id" = String, Path), ("snippet_id" = i64, Path)),
    responses(
        (status = 200, body = Snippet),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    update_project_snippet,
    put,
    "/api/v1/projects/{id}/snippets/{snippet_id}",
    params(("id" = String, Path), ("snippet_id" = i64, Path)),
    request_body = UpdateSnippet,
    responses(
        (status = 200, body = Snippet),
        (status = 400, description = "Invalid input or no changes"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "The author or Maintainer+ required"
        ),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Concurrent change, or archived project"
        ),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    delete_project_snippet,
    delete,
    "/api/v1/projects/{id}/snippets/{snippet_id}",
    params(("id" = String, Path), ("snippet_id" = i64, Path)),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "The author or Maintainer+ required"
        ),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    project_snippet_raw,
    get,
    "/api/v1/projects/{id}/snippets/{snippet_id}/files/{ref}/{file_path}/raw",
    params(
        ("id" = String, Path),
        ("snippet_id" = i64, Path),
        ("ref" = String, Path),
        ("file_path" = String, Path)
    ),
    responses(
        (
            status = 200,
            body = String,
            content_type = "text/plain",
            description = "Same headers as the personal snippet raw endpoint"
        ),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);

#[derive(OpenApi)]
#[openapi(
    paths(
        snippets,
        all_snippets,
        create_snippet,
        snippet,
        update_snippet,
        delete_snippet,
        snippet_raw,
        project_snippets,
        create_project_snippet,
        project_snippet,
        update_project_snippet,
        delete_project_snippet,
        project_snippet_raw
    ),
    components(schemas(
        SnippetFile,
        Snippet,
        NewSnippetFile,
        CreateSnippet,
        SnippetFileAction,
        UpdateSnippet
    ))
)]
pub struct SnippetApi;

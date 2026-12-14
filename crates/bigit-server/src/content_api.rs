//! HTTP contract for repository content written through the API: commits from file
//! actions and the single-file endpoints of the web editor (REPO-9), issue and merge
//! request description templates (ISS-6), and releases with asset links (REPO-10).
//! Field names follow GitLab's REST API.
use crate::planning::{MilestoneRef, UserRef};
use crate::repository::Commit;
use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, post, put},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

/// One change of a commit. `action`: `create`, `update`, `delete`, `move` or `chmod`.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CommitAction {
    pub action: String,
    pub file_path: String,
    /// Source path of a `move`.
    pub previous_path: Option<String>,
    /// File content for `create` and `update` (optional for `move`).
    pub content: Option<String>,
    /// `text` (default) or `base64`.
    pub encoding: Option<String>,
    /// The newest commit touching the file that the editor saw; a newer one is a 409.
    pub last_commit_id: Option<String>,
    /// `chmod` (and `create`): make the file executable.
    pub execute_filemode: Option<bool>,
}

/// `POST /projects/:id/repository/commits`. The commit author is the caller.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateCommit {
    pub branch: String,
    pub commit_message: String,
    /// Create `branch` from this branch when it does not exist.
    pub start_branch: Option<String>,
    pub actions: Vec<CommitAction>,
}

/// Create one file (`POST /repository/files/:file_path`).
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateFile {
    pub branch: String,
    pub commit_message: String,
    pub start_branch: Option<String>,
    pub content: String,
    /// `text` (default) or `base64`.
    pub encoding: Option<String>,
    pub execute_filemode: Option<bool>,
}

/// Replace the content of one file (`PUT /repository/files/:file_path`), keeping its
/// mode (use a `chmod` commit action to change it).
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateFile {
    pub branch: String,
    pub commit_message: String,
    pub start_branch: Option<String>,
    pub content: String,
    /// `text` (default) or `base64`.
    pub encoding: Option<String>,
    /// The newest commit touching the file that the editor saw; a newer one is a 409.
    pub last_commit_id: Option<String>,
}

/// Delete one file (`DELETE /repository/files/:file_path`).
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FileDeletion {
    pub branch: String,
    pub commit_message: String,
    pub start_branch: Option<String>,
    pub last_commit_id: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FileCommitted {
    pub file_path: String,
    pub branch: String,
    /// The new commit.
    pub commit_id: String,
}

/// A description template from the default branch.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TemplateEntry {
    /// The file name without `.md`; use it as `:name`.
    pub key: String,
    pub name: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Template {
    pub name: String,
    pub content: String,
}

/// An asset link of a release. `link_type`: `other`, `runbook`, `image` or `package`.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReleaseLink {
    pub id: i64,
    pub name: String,
    pub url: String,
    pub link_type: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewReleaseLink {
    pub name: String,
    /// `http` or `https` URL, at most 2048 bytes.
    pub url: String,
    pub link_type: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateReleaseLink {
    pub name: Option<String>,
    pub url: Option<String>,
    pub link_type: Option<String>,
}

/// A source archive of the release's tag (the repository archive endpoint).
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReleaseSource {
    /// `zip` or `tar.gz`
    pub format: String,
    pub url: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReleaseAssets {
    pub count: i64,
    pub sources: Vec<ReleaseSource>,
    pub links: Vec<ReleaseLink>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub tag_name: String,
    pub name: String,
    pub description: String,
    pub description_html: String,
    pub created_at: String,
    pub released_at: String,
    /// `released_at` is in the future.
    pub upcoming_release: bool,
    pub author: Option<UserRef>,
    pub commit_id: String,
    pub milestones: Vec<MilestoneRef>,
    pub assets: ReleaseAssets,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewReleaseAssets {
    pub links: Vec<NewReleaseLink>,
}

/// `POST /projects/:id/releases`. A missing tag is created from `ref` (protected tag
/// rules apply).
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateRelease {
    pub tag_name: String,
    /// Branch, tag or commit to create the tag from when it does not exist.
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    /// RFC 3339; defaults to now.
    pub released_at: Option<String>,
    /// Milestone titles of the project or its groups.
    pub milestones: Option<Vec<String>>,
    pub assets: Option<NewReleaseAssets>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateRelease {
    pub name: Option<String>,
    pub description: Option<String>,
    pub released_at: Option<String>,
    /// Replaces the milestones; `[]` removes them.
    pub milestones: Option<Vec<String>>,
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
    create_commit,
    post,
    "/api/v1/projects/{id}/repository/commits",
    params(("id" = String, Path)),
    request_body = CreateCommit,
    responses(
        (
            status = 200,
            body = Commit,
            description = "The new commit; the branch moved like a push"
        ),
        (
            status = 400,
            description = "Invalid action, path or encoding; file exists or is missing; no changes"
        ),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Developer+ required, or the branch is protected"
        ),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "The branch or a file changed (last_commit_id), or archived project"
        ),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    create_file,
    post,
    "/api/v1/projects/{id}/repository/files/{path}",
    params(
        ("id" = String, Path),
        ("path" = String, Path, description = "URL-encoded file path")
    ),
    request_body = CreateFile,
    responses(
        (status = 200, body = FileCommitted),
        (
            status = 400,
            description = "Invalid input or the file exists"
        ),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Developer+ required, or the branch is protected"
        ),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "The branch changed, or archived project"
        ),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    update_file,
    put,
    "/api/v1/projects/{id}/repository/files/{path}",
    params(
        ("id" = String, Path),
        ("path" = String, Path, description = "URL-encoded file path")
    ),
    request_body = UpdateFile,
    responses(
        (status = 200, body = FileCommitted),
        (
            status = 400,
            description = "Invalid input, missing file or no changes"
        ),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Developer+ required, or the branch is protected"
        ),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "The file changed since last_commit_id, or archived project"
        ),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    delete_file,
    delete,
    "/api/v1/projects/{id}/repository/files/{path}",
    params(
        ("id" = String, Path),
        ("path" = String, Path, description = "URL-encoded file path")
    ),
    request_body = FileDeletion,
    responses(
        (status = 204, description = "Deleted in a new commit"),
        (status = 400, description = "Invalid input or missing file"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Developer+ required, or the branch is protected"
        ),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "The file changed since last_commit_id, or archived project"
        )
    )
);
endpoint!(
    templates,
    get,
    "/api/v1/projects/{id}/templates/{type}",
    params(
        ("id" = String, Path),
        (
            "type" = String,
            Path,
            description = "issues or merge_requests"
        )
    ),
    responses(
        (
            status = 200,
            body = [TemplateEntry],
            description =
                "Templates in .bigit/<type>_templates (then .gitlab/) on the default branch"
        ),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    template,
    get,
    "/api/v1/projects/{id}/templates/{type}/{name}",
    params(
        ("id" = String, Path),
        ("type" = String, Path),
        ("name" = String, Path)
    ),
    responses(
        (status = 200, body = Template),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    releases,
    get,
    "/api/v1/projects/{id}/releases",
    params(("id" = String, Path), ("cursor" = Option<String>, Query), ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)),
    responses(
        (status = 200, body = [Release], description = "Newest released_at first"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    latest_release,
    get,
    "/api/v1/projects/{id}/releases/permalink/latest",
    params(("id" = String, Path)),
    responses(
        (
            status = 200,
            body = Release,
            description = "The release with the newest released_at that is not upcoming"
        ),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    release,
    get,
    "/api/v1/projects/{id}/releases/{tag_name}",
    params(("id" = String, Path), ("tag_name" = String, Path)),
    responses(
        (status = 200, body = Release),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    create_release,
    post,
    "/api/v1/projects/{id}/releases",
    params(("id" = String, Path)),
    request_body = CreateRelease,
    responses(
        (status = 200, body = Release),
        (
            status = 400,
            description = "Invalid input, unknown ref or milestone"
        ),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Developer+ required, or the tag is protected"
        ),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "A release for the tag exists, or archived project"
        )
    )
);
endpoint!(
    update_release,
    put,
    "/api/v1/projects/{id}/releases/{tag_name}",
    params(("id" = String, Path), ("tag_name" = String, Path)),
    request_body = UpdateRelease,
    responses(
        (status = 200, body = Release),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Developer+ required, or the tag is protected"
        ),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    delete_release,
    delete,
    "/api/v1/projects/{id}/releases/{tag_name}",
    params(("id" = String, Path), ("tag_name" = String, Path)),
    responses(
        (status = 204, description = "Deleted; the tag is kept"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Developer+ required, or the tag is protected"
        ),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    release_links,
    get,
    "/api/v1/projects/{id}/releases/{tag_name}/assets/links",
    params(("id" = String, Path), ("tag_name" = String, Path)),
    responses(
        (status = 200, body = [ReleaseLink]),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    create_release_link,
    post,
    "/api/v1/projects/{id}/releases/{tag_name}/assets/links",
    params(("id" = String, Path), ("tag_name" = String, Path)),
    request_body = NewReleaseLink,
    responses(
        (status = 200, body = ReleaseLink),
        (status = 400, description = "Invalid name, URL or link type"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Developer+ required, or the tag is protected"
        ),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Duplicate name or URL, or archived project"
        )
    )
);
endpoint!(
    update_release_link,
    put,
    "/api/v1/projects/{id}/releases/{tag_name}/assets/links/{link_id}",
    params(
        ("id" = String, Path),
        ("tag_name" = String, Path),
        ("link_id" = i64, Path)
    ),
    request_body = UpdateReleaseLink,
    responses(
        (status = 200, body = ReleaseLink),
        (status = 400, description = "Invalid name, URL or link type"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Developer+ required, or the tag is protected"
        ),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Duplicate name or URL, or archived project"
        )
    )
);
endpoint!(
    delete_release_link,
    delete,
    "/api/v1/projects/{id}/releases/{tag_name}/assets/links/{link_id}",
    params(
        ("id" = String, Path),
        ("tag_name" = String, Path),
        ("link_id" = i64, Path)
    ),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Developer+ required, or the tag is protected"
        ),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);

#[derive(OpenApi)]
#[openapi(
    paths(
        create_commit,
        create_file,
        update_file,
        delete_file,
        templates,
        template,
        releases,
        latest_release,
        release,
        create_release,
        update_release,
        delete_release,
        release_links,
        create_release_link,
        update_release_link,
        delete_release_link
    ),
    components(schemas(
        CommitAction,
        CreateCommit,
        CreateFile,
        UpdateFile,
        FileDeletion,
        FileCommitted,
        TemplateEntry,
        Template,
        ReleaseLink,
        NewReleaseLink,
        UpdateReleaseLink,
        ReleaseSource,
        ReleaseAssets,
        Release,
        NewReleaseAssets,
        CreateRelease,
        UpdateRelease
    ))
)]
pub struct ContentApi;

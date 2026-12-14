//! HTTP contract for Git LFS settings (REPO-6), project imports (REPO-7) and pull and push
//! mirrors (REPO-8). Field names follow GitLab's REST API where it has an equivalent
//! (`remote_mirrors`, `import_status`, `lfs_enabled`). The Git LFS protocol itself (batch,
//! transfer, locks) is served under `/<project>.git/info/lfs/` like Git smart HTTP and is
//! specified by the Git LFS API, not by this schema.
use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, patch, post, put},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

/// LFS settings and usage of a project.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LfsSettings {
    pub lfs_enabled: bool,
    /// LFS objects linked to the project.
    pub objects_count: i64,
    /// Bytes of those objects.
    pub storage_size: i64,
    /// Largest accepted object, in bytes.
    pub max_object_size: i64,
    /// Largest total of the project's objects, in bytes.
    pub storage_limit: i64,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateLfsSettings {
    pub lfs_enabled: bool,
}

/// A pull or push mirror. Credentials are write-only: neither the password nor the
/// username is ever returned, and `url` never contains credentials.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Mirror {
    pub id: i64,
    pub project_id: i64,
    /// `pull` (this project fetches from the remote) or `push` (it pushes to the remote).
    pub direction: String,
    /// `https://` URL (plain `http://` only for allowlisted destinations), no credentials.
    pub url: String,
    /// `none` or `password` (HTTP Basic: username and password or token).
    pub auth_method: String,
    /// Credentials are stored (sealed).
    pub credentials_set: bool,
    pub enabled: bool,
    /// Only protected branches are mirrored.
    pub only_protected_branches: bool,
    /// Push mirrors: refs that diverged on the remote are left alone (no force push, no
    /// deletion).
    pub keep_divergent_refs: bool,
    /// Pull mirrors: local branches and tags that diverged are overwritten, and refs
    /// deleted upstream are deleted (the default branch never is).
    pub mirror_overwrites_diverged_branches: bool,
    /// Pull mirrors: mirrored updates run pipelines.
    pub mirror_trigger_builds: bool,
    /// Minutes between scheduled runs (5 to 1440). Push mirrors also run after every push.
    pub interval_minutes: i32,
    /// `none`, `scheduled`, `started`, `finished` or `failed`.
    pub update_status: String,
    /// The last failure, as a fixed message (never remote output).
    pub last_error: Option<String>,
    pub last_update_started_at: Option<String>,
    pub last_update_at: Option<String>,
    pub last_successful_update_at: Option<String>,
    /// When the next run is due (null while running or disabled).
    pub next_run_at: Option<String>,
    pub created_at: String,
}

/// Create a mirror (Maintainer). `password` with `auth_method: password`.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateMirror {
    pub direction: String,
    pub url: String,
    pub auth_method: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub enabled: Option<bool>,
    pub only_protected_branches: Option<bool>,
    pub keep_divergent_refs: Option<bool>,
    pub mirror_overwrites_diverged_branches: Option<bool>,
    pub mirror_trigger_builds: Option<bool>,
    pub interval_minutes: Option<i32>,
}

/// Change a mirror; omitted fields keep their value. A new `url` or `auth_method` needs
/// the credentials again (they are bound to the destination).
#[derive(Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateMirror {
    pub url: Option<String>,
    pub auth_method: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub enabled: Option<bool>,
    pub only_protected_branches: Option<bool>,
    pub keep_divergent_refs: Option<bool>,
    pub mirror_overwrites_diverged_branches: Option<bool>,
    pub mirror_trigger_builds: Option<bool>,
    pub interval_minutes: Option<i32>,
}

/// Create a project from another repository. `url` sources clone the repository only;
/// `gitlab` also imports labels, milestones, issues and merge requests through the
/// GitLab REST API (v4). Users who may create projects in the namespace can import.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportProject {
    /// `url`, `github` (repository by URL) or `gitlab`.
    pub source: String,
    /// The repository URL (`url`, `github`), or the GitLab instance URL (`gitlab`, for
    /// example `https://gitlab.example.com`).
    pub url: String,
    /// `gitlab`: the source project's full path (`group/project`) or numeric ID.
    pub source_project: Option<String>,
    /// HTTP username for the repository (default `oauth2` with a token).
    pub username: Option<String>,
    /// Password or access token. For `gitlab` a personal access token with `read_api`
    /// and `read_repository`. Sealed, used only by the importer and deleted when the
    /// import ends.
    pub password: Option<String>,
    pub name: String,
    pub path: String,
    pub namespace_id: i64,
    pub visibility: String,
}

/// The import state of a project (GitLab `import_status`).
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportStatus {
    pub project_id: i64,
    /// `url`, `github` or `gitlab`.
    pub import_source: String,
    /// The source URL, without credentials.
    pub import_url: String,
    pub source_project: Option<String>,
    /// `scheduled`, `started`, `finished` or `failed`.
    pub import_status: String,
    /// `repository`, `labels`, `milestones`, `issues`, `merge_requests` or `done`.
    pub import_stage: String,
    /// A fixed message (never remote output).
    pub import_error: Option<String>,
    /// Counts per entity kind (`issues`, `merge_requests`, `notes`, ...), including
    /// `skipped_*` counts.
    #[schema(value_type = Object)]
    pub stats: serde_json::Value,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

/// The created project and its import.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportedProject {
    pub project: crate::contract::Project,
    pub import: ImportStatus,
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
    lfs_settings,
    get,
    "/api/v1/projects/{id}/lfs",
    params(("id" = String, Path)),
    responses(
        (status = 200, body = LfsSettings),
        (
            status = 404,
            description = "Not found or no access (Reporter+)"
        )
    )
);
endpoint!(
    update_lfs_settings,
    put,
    "/api/v1/projects/{id}/lfs",
    params(("id" = String, Path)),
    request_body = UpdateLfsSettings,
    responses(
        (status = 200, body = LfsSettings),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Maintainer required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    mirrors,
    get,
    "/api/v1/projects/{id}/mirrors",
    params(("id" = String, Path)),
    responses(
        (
            status = 200,
            body = [Mirror],
            description = "Every mirror of the project (at most one pull and ten push mirrors)"
        ),
        (status = 403, description = "Maintainer required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    create_mirror,
    post,
    "/api/v1/projects/{id}/mirrors",
    params(("id" = String, Path)),
    request_body = CreateMirror,
    responses(
        (status = 200, body = Mirror),
        (
            status = 400,
            description = "Invalid input, or a URL that is not allowed"
        ),
        (status = 403, description = "Maintainer required"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Archived project, or a pull mirror already exists"
        ),
        (status = 422, description = "Too many mirrors")
    )
);
endpoint!(
    mirror,
    get,
    "/api/v1/projects/{id}/mirrors/{mirror_id}",
    params(("id" = String, Path), ("mirror_id" = i64, Path)),
    responses(
        (status = 200, body = Mirror),
        (status = 403, description = "Maintainer required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    update_mirror,
    patch,
    "/api/v1/projects/{id}/mirrors/{mirror_id}",
    params(("id" = String, Path), ("mirror_id" = i64, Path)),
    request_body = UpdateMirror,
    responses(
        (status = 200, body = Mirror),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Maintainer required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    delete_mirror,
    delete,
    "/api/v1/projects/{id}/mirrors/{mirror_id}",
    params(("id" = String, Path), ("mirror_id" = i64, Path)),
    responses(
        (status = 204, description = "Deleted"),
        (status = 403, description = "Maintainer required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    sync_mirror,
    post,
    "/api/v1/projects/{id}/mirrors/{mirror_id}/sync",
    params(("id" = String, Path), ("mirror_id" = i64, Path)),
    responses(
        (status = 202, description = "Scheduled"),
        (status = 403, description = "Maintainer required"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Mirror disabled or project archived"
        ),
        (
            status = 429,
            description = "Synced too recently (Retry-After)"
        )
    )
);
endpoint!(
    import_project,
    post,
    "/api/v1/projects/import",
    request_body = ImportProject,
    responses(
        (status = 200, body = ImportedProject),
        (
            status = 400,
            description = "Invalid input, or a URL that is not allowed"
        ),
        (status = 404, description = "Namespace not found"),
        (
            status = 403,
            description = "Cannot create projects in the namespace"
        ),
        (status = 409, description = "Path taken"),
        (status = 429, description = "Too many imports")
    )
);
endpoint!(
    import_status,
    get,
    "/api/v1/projects/{id}/import",
    params(("id" = String, Path)),
    responses(
        (status = 200, body = ImportStatus),
        (
            status = 404,
            description = "Not found, no access, or not imported"
        )
    )
);

#[derive(OpenApi)]
#[openapi(
    paths(
        lfs_settings,
        update_lfs_settings,
        mirrors,
        create_mirror,
        mirror,
        update_mirror,
        delete_mirror,
        sync_mirror,
        import_project,
        import_status
    ),
    components(schemas(
        LfsSettings,
        UpdateLfsSettings,
        Mirror,
        CreateMirror,
        UpdateMirror,
        ImportProject,
        ImportStatus,
        ImportedProject
    ))
)]
pub struct RemotesApi;

//! HTTP contract of the package registries for the UI and clients (M6, docs/REGISTRY.md
//! §2, docs/API.md "Registry and packages"): package lists and details, deletes, the
//! project's package setting, and the generic package API. Field names follow GitLab's
//! packages API where it has an equivalent. The npm and cargo client protocols are
//! specified by those tools, not here.
use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, put},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageUser {
    pub id: i64,
    pub username: String,
    pub name: String,
    #[serde(default)]
    pub avatar_path: Option<String>,
}

/// The pipeline whose job published the package (`CI_JOB_TOKEN`).
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PackagePipeline {
    pub id: i64,
    pub iid: i64,
    pub status: String,
    #[serde(rename = "ref")]
    pub ref_name: String,
    pub sha: String,
}

/// One version of a package.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub id: i64,
    pub project_id: i64,
    /// `npm`, `cargo` or `generic`.
    pub package_type: String,
    pub name: String,
    pub version: String,
    /// `default`, `hidden` (generic uploads with `status=hidden`) or `yanked` (cargo).
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
    pub files_count: i64,
    /// Bytes of all files of the version.
    pub size: i64,
    pub creator: Option<PackageUser>,
    pub pipeline: Option<PackagePipeline>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageFile {
    pub id: i64,
    pub package_id: i64,
    pub file_name: String,
    pub size: i64,
    pub file_sha256: String,
    /// npm tarballs only.
    pub file_sha1: Option<String>,
    /// npm tarballs only (hex; the npm `integrity` is its base64).
    pub file_sha512: Option<String>,
    pub created_at: String,
}

/// Another version of the same package.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageVersion {
    pub id: i64,
    pub version: String,
    pub status: String,
    pub created_at: String,
}

/// A package version with what its page shows.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageDetail {
    #[serde(flatten)]
    pub package: Package,
    /// npm: the version's `package.json` fields (without `dist` and `readme`); cargo:
    /// `{index: <sparse index line>, info: {description, license, homepage, repository,
    /// documentation, keywords, categories, authors}}`; generic: `{}`.
    #[schema(value_type = Object)]
    pub metadata: serde_json::Value,
    /// The README rendered to sanitized HTML (npm and cargo).
    pub readme_html: Option<String>,
    /// npm dist-tags pointing at this version.
    pub tags: Vec<String>,
    /// The files of the version (at most 1000).
    pub files: Vec<PackageFile>,
    /// The newest versions of the package (at most 100), this one included.
    pub versions: Vec<PackageVersion>,
    /// What clients configure: npm `https://…/api/v1/packages/npm/`, cargo
    /// `sparse+https://…/api/v1/packages/cargo/<top-level namespace>/index/`, generic
    /// `https://…/api/v1/projects/<id>/packages/generic`.
    pub registry_url: String,
}

/// The package registry of a project.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageSettings {
    pub packages_enabled: bool,
    /// Bytes stored by all packages of the project.
    pub used_bytes: i64,
    pub files_count: i64,
    /// The per-project quota in bytes (0: unlimited).
    pub quota_bytes: i64,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageSettingsInput {
    pub packages_enabled: bool,
}

/// Answer of a generic upload (without `select=package_file`).
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GenericUploaded {
    /// `201 Created`.
    pub message: String,
    pub package_id: i64,
    pub package_file_id: i64,
    pub file_name: String,
    pub size: i64,
    pub file_sha256: String,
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
    project_packages,
    get,
    "/api/v1/projects/{id}/packages",
    params(
        ("id" = String, Path),
        ("package_type" = Option<String>, Query, description = "npm, cargo or generic"),
        ("package_name" = Option<String>, Query, description = "Case-insensitive substring of the name"),
        ("status" = Option<String>, Query, description = "default, hidden or yanked (default: all but hidden)"),
        ("cursor" = Option<i64>, Query, description = "Versions with a smaller id (keyset, newest first)"),
        ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)
    ),
    responses(
        (status = 200, body = Vec<Package>, description = "Newest first; `Link`/`X-Next-Cursor` give the next page"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found or packages disabled")
    )
);
endpoint!(
    project_package,
    get,
    "/api/v1/projects/{id}/packages/{package_id}",
    params(("id" = String, Path), ("package_id" = i64, Path)),
    responses(
        (status = 200, body = PackageDetail),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found or packages disabled")
    )
);
endpoint!(
    delete_project_package,
    delete,
    "/api/v1/projects/{id}/packages/{package_id}",
    params(("id" = String, Path), ("package_id" = i64, Path)),
    responses(
        (
            status = 204,
            description = "Deleted with its files (audited)"
        ),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    delete_package_file,
    delete,
    "/api/v1/projects/{id}/packages/{package_id}/package_files/{file_id}",
    params(
        ("id" = String, Path),
        ("package_id" = i64, Path),
        ("file_id" = i64, Path)
    ),
    responses(
        (status = 204, description = "Deleted (audited)"),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    download_package_file,
    get,
    "/api/v1/projects/{id}/packages/{package_id}/package_files/{file_id}/download",
    params(
        ("id" = String, Path),
        ("package_id" = i64, Path),
        ("file_id" = i64, Path)
    ),
    responses(
        (
            status = 200,
            content_type = "application/octet-stream",
            description = "The file as an attachment; the SHA-256 is the ETag"
        ),
        (status = 304, description = "Not modified"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    package_settings,
    get,
    "/api/v1/projects/{id}/packages/settings",
    params(("id" = String, Path)),
    responses(
        (status = 200, body = PackageSettings),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    update_package_settings,
    put,
    "/api/v1/projects/{id}/packages/settings",
    params(("id" = String, Path)),
    request_body = PackageSettingsInput,
    responses(
        (status = 200, body = PackageSettings),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    upload_generic_package,
    put,
    "/api/v1/projects/{id}/packages/generic/{name}/{version}/{file}",
    params(
        ("id" = String, Path, description = "Project id or URL-encoded path"),
        ("name" = String, Path, description = "1-255 of `A-Za-z0-9._-`, not starting with `.` or `-`"),
        ("version" = String, Path, description = "Same rules plus `+`; not `latest`"),
        ("file" = String, Path, description = "Same rules plus `+~@`"),
        ("status" = Option<String>, Query, description = "default or hidden (hidden versions are left out of the package list)"),
        ("select" = Option<String>, Query, description = "package_file: answer the stored file")
    ),
    request_body(content = Vec<u8>, content_type = "application/octet-stream", description = "The file, streamed"),
    responses(
        (status = 201, body = GenericUploaded, description = "Stored; with `select=package_file` the body is a PackageFile"),
        (status = 400, description = "Invalid name, version, file name or query"),
        (status = 401, description = "A token is required: PAT (write_package or api), project or deploy token with write_package, or JOB-TOKEN"),
        (status = 403, description = "Developer role or the write_package scope required"),
        (status = 404, description = "Not found or packages disabled"),
        (status = 409, description = "The version already has a file of that name"),
        (status = 413, description = "Larger than the generic package limit, or over the project's quota"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    download_generic_package,
    get,
    "/api/v1/projects/{id}/packages/generic/{name}/{version}/{file}",
    params(
        (
            "id" = String,
            Path,
            description = "Project id or URL-encoded path"
        ),
        ("name" = String, Path),
        (
            "version" = String,
            Path,
            description = "A version, or `latest` for the newest by SemVer"
        ),
        ("file" = String, Path)
    ),
    responses(
        (
            status = 200,
            content_type = "application/octet-stream",
            description = "The file as an attachment; the SHA-256 is the ETag (HEAD supported)"
        ),
        (status = 304, description = "Not modified"),
        (status = 401, description = "A token is required"),
        (
            status = 403,
            description = "The token lacks a package scope"
        ),
        (status = 404, description = "Not found")
    )
);

#[derive(OpenApi)]
#[openapi(
    paths(
        project_packages,
        project_package,
        delete_project_package,
        delete_package_file,
        download_package_file,
        package_settings,
        update_package_settings,
        upload_generic_package,
        download_generic_package
    ),
    components(schemas(
        PackageUser,
        PackagePipeline,
        Package,
        PackageFile,
        PackageVersion,
        PackageDetail,
        PackageSettings,
        PackageSettingsInput,
        GenericUploaded
    ))
)]
pub struct PackagesApi;

//! HTTP contract of the container registry for the UI and clients (M5, docs/REGISTRY.md,
//! docs/API.md "Registry and packages"): repositories, tags with scan and signature
//! badges, vulnerability findings, cleanup policies, registry settings, trusted signing
//! keys, garbage collection and the Docker token endpoint. Field names follow GitLab's
//! container registry API where it has an equivalent. The OCI distribution API itself is
//! served on the registry host and is specified by the OCI distribution spec, not here.
use std::collections::BTreeMap;

use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, post, put},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegistryRepository {
    pub id: i64,
    pub project_id: i64,
    /// The image name below the project path (`""` for the project's own repository).
    pub name: String,
    /// The full repository name, `<project path>[/<name>]`.
    pub path: String,
    /// `<registry host>/<path>`, what `docker pull` takes.
    pub location: String,
    pub tags_count: i64,
    pub created_at: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegistryUser {
    pub id: i64,
    pub username: String,
    pub name: String,
    #[serde(default)]
    pub avatar_path: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegistryPlatform {
    pub os: String,
    pub architecture: String,
    pub variant: Option<String>,
    /// The platform manifest of a multi-arch index (`null` for a single image).
    pub digest: Option<String>,
}

/// Vulnerability scan state and counts.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ScanSummary {
    /// `not_scanned`, `pending`, `scanning`, `done`, `failed` or `unsupported`. For a
    /// multi-arch index: the least advanced platform state and the highest counts.
    pub status: String,
    pub scanner_version: Option<String>,
    pub scanned_at: Option<String>,
    pub error: Option<String>,
    pub critical: i32,
    pub high: i32,
    pub medium: i32,
    pub low: i32,
    pub unknown: i32,
}

/// cosign signature badge.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SignatureBadge {
    /// `verified` (a trusted key verified a signature), `unknown_key` (signed, but by no
    /// trusted key), `unsigned` or `pending` (not checked yet).
    pub status: String,
    pub key_id: Option<i64>,
    pub key_name: Option<String>,
    pub checked_at: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegistryTag {
    pub name: String,
    /// `<repository path>:<tag>`
    pub path: String,
    /// `<registry host>/<repository path>:<tag>`
    pub location: String,
    pub digest: String,
    pub media_type: String,
    pub artifact_type: Option<String>,
    /// Config plus layers in bytes; for a multi-arch index the sum over its platforms.
    pub total_size: i64,
    pub created_at: String,
    pub pushed_by: Option<RegistryUser>,
    pub last_pulled_at: Option<String>,
    pub platforms: Vec<RegistryPlatform>,
    pub scan: ScanSummary,
    pub signature: SignatureBadge,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageConfig {
    pub architecture: Option<String>,
    pub os: Option<String>,
    pub variant: Option<String>,
    pub created: Option<String>,
    pub labels: BTreeMap<String, String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageLayer {
    pub digest: String,
    pub media_type: String,
    pub size: i64,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageManifestEntry {
    pub digest: String,
    pub media_type: String,
    pub size: i64,
    pub platform: Option<RegistryPlatform>,
    pub config: Option<ImageConfig>,
    pub scan: ScanSummary,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegistryTagDetail {
    pub tag: RegistryTag,
    /// Image config summary (single images only).
    pub config: Option<ImageConfig>,
    /// Config and layer blobs of a single image.
    pub layers: Vec<ImageLayer>,
    /// Platform manifests of a multi-arch index.
    pub manifests: Vec<ImageManifestEntry>,
    pub subject_digest: Option<String>,
    /// The manifest's annotations.
    #[schema(value_type = Option<Object>)]
    pub annotations: Option<serde_json::Value>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PlatformScan {
    pub digest: String,
    pub platform: Option<RegistryPlatform>,
    pub summary: ScanSummary,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TagScan {
    pub summary: ScanSummary,
    /// One entry per platform of a multi-arch index (empty for a single image).
    pub platforms: Vec<PlatformScan>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Vulnerability {
    /// CVE or advisory id.
    pub vulnerability_id: String,
    pub package_name: String,
    pub installed_version: Option<String>,
    pub fixed_version: Option<String>,
    /// `CRITICAL`, `HIGH`, `MEDIUM`, `LOW` or `UNKNOWN`
    pub severity: String,
    pub title: Option<String>,
    /// An `https` reference.
    pub url: Option<String>,
    /// OS packages or the language lock file the package was found in.
    pub target: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageSignature {
    /// The signed manifest (the tag's digest or one of its platforms).
    pub manifest_digest: String,
    /// The cosign signature manifest.
    pub signature_digest: String,
    pub verified: bool,
    pub key_id: Option<i64>,
    pub key_name: Option<String>,
    pub checked_at: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CleanupPolicy {
    pub enabled: bool,
    /// `1d`, `7d`, `14d`, `1month` or `3month`
    pub cadence: String,
    /// 1, 5, 10, 25, 50 or 100
    pub keep_n: Option<i32>,
    /// `7d`, `14d`, `30d`, `60d` or `90d`
    pub older_than: Option<String>,
    /// Tags whose whole name matches are removed (RE2 syntax, at most 255 characters).
    pub name_regex: Option<String>,
    /// Tags whose whole name matches are kept.
    pub name_regex_keep: Option<String>,
    pub next_run_at: Option<String>,
    pub last_run_at: Option<String>,
    pub last_run_deleted: Option<i32>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CleanupPolicyInput {
    pub enabled: bool,
    pub cadence: String,
    pub keep_n: Option<i32>,
    pub older_than: Option<String>,
    pub name_regex: Option<String>,
    pub name_regex_keep: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CleanupPreviewTag {
    pub repository_id: i64,
    pub repository_path: String,
    pub name: String,
    pub created_at: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CleanupPreview {
    /// Tags the policy would delete now (at most 1000 listed).
    pub tags: Vec<CleanupPreviewTag>,
    pub total: i64,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegistrySettings {
    pub registry_enabled: bool,
    /// Pulls of manifests without a signature verified by a trusted key are denied.
    pub require_signed_images: bool,
    /// Bytes of distinct blobs linked to the project's repositories.
    pub storage_size: i64,
    /// The most `storage_size` may reach (0: unlimited): uploads and mounts that would
    /// exceed it are refused with `DENIED`.
    pub quota_bytes: i64,
    /// The registry host (`docker login <registry_host>`).
    pub registry_host: String,
    /// `<registry host>/<project path>`
    pub image_prefix: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegistrySettingsInput {
    pub registry_enabled: Option<bool>,
    pub require_signed_images: Option<bool>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SigningKey {
    pub id: i64,
    pub name: String,
    /// `ecdsa-p256` or `ed25519`
    pub algorithm: String,
    /// SHA-256 of the DER public key, hex.
    pub fingerprint: String,
    /// PEM `PUBLIC KEY` block.
    pub public_key: String,
    /// `project`, `group` or `instance`
    pub scope: String,
    pub created_at: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateSigningKey {
    /// At most 100 characters.
    pub name: String,
    /// One PEM `PUBLIC KEY` block (ECDSA P-256 or Ed25519), e.g. `cosign.pub`.
    pub public_key: String,
}

/// Docker token-auth response.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegistryToken {
    pub token: String,
    pub access_token: String,
    pub expires_in: i64,
    pub issued_at: String,
}

// Bind the documented path and verb to the same Axum registration.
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
    registry_repositories,
    get,
    "/api/v1/projects/{id}/registry/repositories",
    params(
        ("id" = String, Path),
        ("cursor" = Option<i64>, Query, description = "Repositories with a larger id (keyset)"),
        ("per_page" = Option<i64>, Query)
    ),
    responses(
        (status = 200, body = Vec<RegistryRepository>, description = "`Link`/`X-Next-Cursor` give the next page"),
        (status = 400, description = "Invalid input"),
        (status = 404, description = "Not found or registry disabled")
    )
);
endpoint!(
    registry_repository,
    get,
    "/api/v1/projects/{id}/registry/repositories/{repository_id}",
    params(("id" = String, Path), ("repository_id" = i64, Path)),
    responses(
        (status = 200, body = RegistryRepository),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    delete_registry_repository,
    delete,
    "/api/v1/projects/{id}/registry/repositories/{repository_id}",
    params(("id" = String, Path), ("repository_id" = i64, Path)),
    responses(
        (status = 204),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    registry_tags,
    get,
    "/api/v1/projects/{id}/registry/repositories/{repository_id}/tags",
    params(
        ("id" = String, Path),
        ("repository_id" = i64, Path),
        ("cursor" = Option<String>, Query, description = "Tags after this name (byte order)"),
        ("per_page" = Option<i64>, Query)
    ),
    responses(
        (status = 200, body = Vec<RegistryTag>, description = "`Link`/`X-Next-Cursor` give the next page"),
        (status = 400, description = "Invalid input"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    registry_tag,
    get,
    "/api/v1/projects/{id}/registry/repositories/{repository_id}/tags/{tag}",
    params(
        ("id" = String, Path),
        ("repository_id" = i64, Path),
        ("tag" = String, Path)
    ),
    responses(
        (status = 200, body = RegistryTagDetail),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    delete_registry_tag,
    delete,
    "/api/v1/projects/{id}/registry/repositories/{repository_id}/tags/{tag}",
    params(
        ("id" = String, Path),
        ("repository_id" = i64, Path),
        ("tag" = String, Path)
    ),
    responses(
        (status = 204),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    registry_tag_scan,
    get,
    "/api/v1/projects/{id}/registry/repositories/{repository_id}/tags/{tag}/scan",
    params(
        ("id" = String, Path),
        ("repository_id" = i64, Path),
        ("tag" = String, Path)
    ),
    responses(
        (status = 200, body = TagScan),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    rescan_registry_tag,
    post,
    "/api/v1/projects/{id}/registry/repositories/{repository_id}/tags/{tag}/scan",
    params(
        ("id" = String, Path),
        ("repository_id" = i64, Path),
        ("tag" = String, Path)
    ),
    responses(
        (
            status = 202,
            body = TagScan,
            description = "Scans queued again"
        ),
        (status = 403, description = "Developer role required"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    registry_tag_vulnerabilities,
    get,
    "/api/v1/projects/{id}/registry/repositories/{repository_id}/tags/{tag}/vulnerabilities",
    params(
        ("id" = String, Path),
        ("repository_id" = i64, Path),
        ("tag" = String, Path),
        ("digest" = Option<String>, Query, description = "Platform manifest of a multi-arch tag (default: the first platform)"),
        ("severity" = Option<String>, Query, description = "Comma-separated severities, e.g. `CRITICAL,HIGH`"),
        ("cursor" = Option<i32>, Query, description = "Findings after this position (keyset)"),
        ("per_page" = Option<i64>, Query)
    ),
    responses(
        (status = 200, body = Vec<Vulnerability>, description = "Most severe first; `Link`/`X-Next-Cursor` give the next page"),
        (status = 400, description = "Invalid input"),
        (status = 404, description = "Not found or not scanned")
    )
);
endpoint!(
    registry_tag_signatures,
    get,
    "/api/v1/projects/{id}/registry/repositories/{repository_id}/tags/{tag}/signatures",
    params(("id" = String, Path), ("repository_id" = i64, Path), ("tag" = String, Path)),
    responses(
        (status = 200, body = Vec<ImageSignature>),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    registry_cleanup_policy,
    get,
    "/api/v1/projects/{id}/registry/cleanup_policy",
    params(("id" = String, Path)),
    responses(
        (status = 200, body = CleanupPolicy),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    update_registry_cleanup_policy,
    put,
    "/api/v1/projects/{id}/registry/cleanup_policy",
    params(("id" = String, Path)),
    request_body = CleanupPolicyInput,
    responses(
        (status = 200, body = CleanupPolicy),
        (status = 400, description = "Invalid policy (see detail)"),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    registry_cleanup_preview,
    post,
    "/api/v1/projects/{id}/registry/cleanup_policy/dry_run",
    params(("id" = String, Path)),
    request_body = CleanupPolicyInput,
    responses(
        (
            status = 200,
            body = CleanupPreview,
            description = "What the given policy would delete now"
        ),
        (status = 400, description = "Invalid policy"),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    registry_settings,
    get,
    "/api/v1/projects/{id}/registry/settings",
    params(("id" = String, Path)),
    responses(
        (status = 200, body = RegistrySettings),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    update_registry_settings,
    put,
    "/api/v1/projects/{id}/registry/settings",
    params(("id" = String, Path)),
    request_body = RegistrySettingsInput,
    responses(
        (status = 200, body = RegistrySettings),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    project_signing_keys,
    get,
    "/api/v1/projects/{id}/signing_keys",
    params(("id" = String, Path), ("cursor" = Option<i64>, Query), ("per_page" = Option<i64>, Query)),
    responses(
        (status = 200, body = Vec<SigningKey>),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    create_project_signing_key,
    post,
    "/api/v1/projects/{id}/signing_keys",
    params(("id" = String, Path)),
    request_body = CreateSigningKey,
    responses(
        (status = 201, body = SigningKey),
        (status = 400, description = "Invalid name or key"),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "The key is already trusted here"
        )
    )
);
endpoint!(
    delete_project_signing_key,
    delete,
    "/api/v1/projects/{id}/signing_keys/{key_id}",
    params(("id" = String, Path), ("key_id" = i64, Path)),
    responses(
        (status = 204),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    group_signing_keys,
    get,
    "/api/v1/groups/{id}/signing_keys",
    params(("id" = i64, Path), ("cursor" = Option<i64>, Query), ("per_page" = Option<i64>, Query)),
    responses(
        (status = 200, body = Vec<SigningKey>),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    create_group_signing_key,
    post,
    "/api/v1/groups/{id}/signing_keys",
    params(("id" = i64, Path)),
    request_body = CreateSigningKey,
    responses(
        (status = 201, body = SigningKey),
        (status = 400, description = "Invalid name or key"),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "The key is already trusted here"
        )
    )
);
endpoint!(
    delete_group_signing_key,
    delete,
    "/api/v1/groups/{id}/signing_keys/{key_id}",
    params(("id" = i64, Path), ("key_id" = i64, Path)),
    responses(
        (status = 204),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    instance_signing_keys,
    get,
    "/api/v1/admin/signing_keys",
    params(("cursor" = Option<i64>, Query), ("per_page" = Option<i64>, Query)),
    responses(
        (status = 200, body = Vec<SigningKey>),
        (status = 404, description = "Administrator in sudo mode required")
    )
);
endpoint!(
    create_instance_signing_key,
    post,
    "/api/v1/admin/signing_keys",
    request_body = CreateSigningKey,
    responses(
        (status = 201, body = SigningKey),
        (status = 400, description = "Invalid name or key"),
        (
            status = 404,
            description = "Administrator in sudo mode required"
        ),
        (
            status = 409,
            description = "The key is already trusted here"
        )
    )
);
endpoint!(
    delete_instance_signing_key,
    delete,
    "/api/v1/admin/signing_keys/{key_id}",
    params(("key_id" = i64, Path)),
    responses((status = 204), (status = 404, description = "Not found"))
);
endpoint!(
    registry_gc,
    post,
    "/api/v1/admin/registry/gc",
    responses(
        (
            status = 202,
            description = "A garbage collection run was started"
        ),
        (
            status = 404,
            description = "Administrator in sudo mode required"
        )
    )
);
endpoint!(
    registry_token,
    get,
    "/-/registry/token",
    params(
        ("service" = String, Query, description = "The registry host"),
        ("scope" = Option<String>, Query, description = "`repository:<name>:<actions>`; repeat or separate with spaces"),
        ("account" = Option<String>, Query)
    ),
    responses(
        (status = 200, body = RegistryToken, description = "ES256 JWT holding the granted subset of the requested access"),
        (status = 400, description = "Invalid service or scope"),
        (status = 401, description = "Basic credentials required: a PAT, deploy or project token, or CI_JOB_TOKEN"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    registry_jwks,
    get,
    "/internal/registry/jwks",
    responses(
        (
            status = 200,
            body = Object,
            description = "JWKS of the registry token keys (current and previous)"
        ),
        (status = 404, description = "Registry disabled")
    )
);

#[derive(OpenApi)]
#[openapi(
    paths(
        registry_repositories,
        registry_repository,
        delete_registry_repository,
        registry_tags,
        registry_tag,
        delete_registry_tag,
        registry_tag_scan,
        rescan_registry_tag,
        registry_tag_vulnerabilities,
        registry_tag_signatures,
        registry_cleanup_policy,
        update_registry_cleanup_policy,
        registry_cleanup_preview,
        registry_settings,
        update_registry_settings,
        project_signing_keys,
        create_project_signing_key,
        delete_project_signing_key,
        group_signing_keys,
        create_group_signing_key,
        delete_group_signing_key,
        instance_signing_keys,
        create_instance_signing_key,
        delete_instance_signing_key,
        registry_gc,
        registry_token,
        registry_jwks
    ),
    components(schemas(
        RegistryRepository,
        RegistryUser,
        RegistryPlatform,
        ScanSummary,
        SignatureBadge,
        RegistryTag,
        ImageConfig,
        ImageLayer,
        ImageManifestEntry,
        RegistryTagDetail,
        PlatformScan,
        TagScan,
        Vulnerability,
        ImageSignature,
        CleanupPolicy,
        CleanupPolicyInput,
        CleanupPreviewTag,
        CleanupPreview,
        RegistrySettings,
        RegistrySettingsInput,
        SigningKey,
        CreateSigningKey,
        RegistryToken
    ))
)]
pub struct RegistryApi;

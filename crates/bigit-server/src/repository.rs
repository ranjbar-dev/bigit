//! Shared HTTP contract for repository operations. Internal hook messages are not public API routes.
use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, patch, post},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TreeEntry {
    pub id: String,
    pub name: String,
    pub path: String,
    pub kind: String,
    pub mode: String,
}
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RepositoryFile {
    pub rendered_html: Option<String>,
    pub id: String,
    pub path: String,
    pub size: u64,
    /// Hexadecimal SHA-256 of the content; null when `content` is.
    pub sha256: Option<String>,
    pub encoding: String,
    pub content: Option<String>,
}
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Commit {
    pub id: String,
    pub title: String,
    pub message: String,
    pub parent_ids: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    pub authored_at: String,
    pub committer_name: String,
    pub committer_email: String,
    pub committed_at: String,
    /// The active account owning `author_email` as a verified address; `null` when none
    /// matches and always `null` for anonymous viewers.
    #[serde(default)]
    pub author_user: Option<crate::planning::UserRef>,
    /// The active account owning `committer_email` as a verified address (as `author_user`).
    #[serde(default)]
    pub committer_user: Option<crate::planning::UserRef>,
}
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FileDiff {
    pub old_path: String,
    pub new_path: String,
    pub diff: String,
    pub new_file: bool,
    pub deleted_file: bool,
    pub renamed_file: bool,
    pub binary: bool,
    pub truncated: bool,
}
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    /// Commits reachable from `to` but not from `from` (newest first, at most 100).
    pub commits: Vec<Commit>,
    /// The changes from the merge base (or from `from` when `straight`) to `to`.
    pub diffs: Vec<FileDiff>,
    pub truncated: bool,
    /// The merge base the diffs start from; `null` with `straight=true` or when the refs
    /// share no history (the diffs then start at `from`).
    pub merge_base_sha: Option<String>,
}
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BlameRange {
    pub commit: Commit,
    pub start: u32,
    pub lines: Vec<String>,
}
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Signature {
    pub status: String,
    pub key_id: Option<String>,
    pub user_id: Option<i64>,
}
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RepositoryRef {
    pub name: String,
    pub target: String,
    pub protected: bool,
    pub default: bool,
}
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateRef {
    pub name: String,
    pub ref_name: String,
}
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Protection {
    pub kind: String,
    pub pattern: String,
    pub push_access_level: i16,
    pub merge_access_level: i16,
    pub allow_force_push: bool,
    pub allow_delete: bool,
    pub require_signed_commits: bool,
    pub required_approvals: i16,
    /// Code owners are not supported: must be `false` (`true` is refused with 400).
    pub code_owner_approval: bool,
}
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProtectedRef {
    pub id: i64,
    pub project_id: i64,
    pub kind: String,
    pub pattern: String,
    pub push_access_level: i16,
    pub merge_access_level: i16,
    pub allow_force_push: bool,
    pub allow_delete: bool,
    pub require_signed_commits: bool,
    pub required_approvals: i16,
    /// Always `false` (code owners are not supported).
    pub code_owner_approval: bool,
}
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RefUpdate {
    pub old_sha: String,
    pub new_sha: String,
    pub ref_name: String,
}
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HookInput {
    pub project_id: i64,
    pub user_id: i64,
    pub updates: Vec<RefUpdate>,
    /// `git push -o` values as Git passed them to the hook (untrusted; CI reads
    /// `ci.skip` and `ci.variable=KEY=VALUE`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub push_options: Vec<String>,
}
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HookResult {
    pub allowed: bool,
    pub message: String,
}

/// The newest commit that touched one entry of a directory.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TreeCommit {
    /// The entry's path, as in `TreeEntry`.
    pub path: String,
    pub commit_id: String,
    pub title: String,
    pub committed_at: String,
}
/// The "Project information" of a repository's home page, for its default branch.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RepositorySummary {
    pub commit_count: u64,
    pub branch_count: u64,
    pub tag_count: u64,
    /// Bytes of Git objects on disk.
    pub repository_size: u64,
    /// Paths of well-known files in the root directory; `null` when missing.
    pub readme: Option<String>,
    pub license: Option<String>,
    pub changelog: Option<String>,
    pub contributing: Option<String>,
    /// The CI/CD configuration file that pipelines use.
    pub ci_config: Option<String>,
    /// When the project was created.
    pub created_at: String,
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
endpoint!(tree,get,"/api/v1/projects/{id}/repository/tree",params(("id"=String,Path),("ref"=Option<String>,Query),("path"=Option<String>,Query),("recursive"=Option<bool>,Query),("cursor"=Option<String>,Query),("per_page"=Option<i64>,Query)),responses((status=200,body=[TreeEntry]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Insufficient role"),(status=404,description="Not found"),(status=409,description="Ref conflict"),(status=413,description="Too large")));
endpoint!(tree_commits,get,"/api/v1/projects/{id}/repository/tree/commits",params(("id"=String,Path),("ref"=Option<String>,Query),("path"=Option<String>,Query),("cursor"=Option<String>,Query),("per_page"=Option<i64>,Query,maximum=25)),responses((status=200,body=[TreeCommit],description="The last commit of each entry, in the order of the tree"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    summary,
    get,
    "/api/v1/projects/{id}/repository/summary",
    params(("id" = String, Path)),
    responses(
        (status = 200, body = RepositorySummary),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(file,get,"/api/v1/projects/{id}/repository/files/{path}",params(("id"=String,Path),("path"=String,Path),("ref"=Option<String>,Query)),responses((status=200,body=RepositoryFile),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Insufficient role"),(status=404,description="Not found"),(status=409,description="Ref conflict"),(status=413,description="Too large")));
endpoint!(raw_file,get,"/api/v1/projects/{id}/repository/files/{path}/raw",params(("id"=String,Path),("path"=String,Path),("ref"=Option<String>,Query)),responses((status=200,body=Vec<u8>,content_type="application/octet-stream"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Insufficient role"),(status=404,description="Not found"),(status=409,description="Ref conflict"),(status=413,description="Too large")));
endpoint!(blame,get,"/api/v1/projects/{id}/repository/blame/{path}",params(("id"=String,Path),("path"=String,Path),("ref"=Option<String>,Query),("cursor"=Option<String>,Query),("per_page"=Option<i64>,Query)),responses((status=200,body=[BlameRange]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Insufficient role"),(status=404,description="Not found"),(status=409,description="Ref conflict"),(status=413,description="Too large")));
endpoint!(commits,get,"/api/v1/projects/{id}/repository/commits",params(("id"=String,Path),("ref"=Option<String>,Query),("path"=Option<String>,Query),("since"=Option<String>,Query),("until"=Option<String>,Query),("cursor"=Option<String>,Query),("per_page"=Option<i64>,Query)),responses((status=200,body=[Commit]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Insufficient role"),(status=404,description="Not found"),(status=409,description="Ref conflict"),(status=413,description="Too large")));
endpoint!(
    commit,
    get,
    "/api/v1/projects/{id}/repository/commits/{sha}",
    params(("id" = String, Path), ("sha" = String, Path)),
    responses(
        (status = 200, body = Commit),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Ref conflict"),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    commit_diff,
    get,
    "/api/v1/projects/{id}/repository/commits/{sha}/diff",
    params(("id" = String, Path), ("sha" = String, Path)),
    responses(
        (status = 200, body = [FileDiff]),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Ref conflict"),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    commit_signature,
    get,
    "/api/v1/projects/{id}/repository/commits/{sha}/signature",
    params(("id" = String, Path), ("sha" = String, Path)),
    responses(
        (status = 200, body = Signature),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Ref conflict"),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    compare,
    get,
    "/api/v1/projects/{id}/repository/compare",
    params(
        ("id" = String, Path),
        ("from" = String, Query),
        ("to" = String, Query),
        (
            "straight" = Option<bool>,
            Query,
            description = "false (default): diff from the merge base of from and to; true: diff from from directly"
        )
    ),
    responses(
        (status = 200, body = Comparison),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Ref conflict"),
        (status = 413, description = "Too large")
    )
);
endpoint!(archive_zip,get,"/api/v1/projects/{id}/repository/archive.zip",params(("id"=String,Path),("sha"=Option<String>,Query)),responses((status=200,body=Vec<u8>,content_type="application/octet-stream"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Insufficient role"),(status=404,description="Not found"),(status=409,description="Ref conflict"),(status=413,description="Too large")));
endpoint!(archive_tar,get,"/api/v1/projects/{id}/repository/archive.tar.gz",params(("id"=String,Path),("sha"=Option<String>,Query)),responses((status=200,body=Vec<u8>,content_type="application/octet-stream"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Insufficient role"),(status=404,description="Not found"),(status=409,description="Ref conflict"),(status=413,description="Too large")));
endpoint!(checksums,get,"/api/v1/projects/{id}/repository/checksums",params(("id"=String,Path),("sha"=Option<String>,Query)),responses((status=200,body=Vec<u8>,content_type="application/octet-stream"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Insufficient role"),(status=404,description="Not found"),(status=409,description="Ref conflict"),(status=413,description="Too large"),(status=422,description="A stored file does not match its Git object ID"),(status=429,description="Too many checksum runs")));
endpoint!(branches,get,"/api/v1/projects/{id}/repository/branches",params(("id"=String,Path),("cursor"=Option<String>,Query),("per_page"=Option<i64>,Query)),responses((status=200,body=[RepositoryRef]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Insufficient role"),(status=404,description="Not found"),(status=409,description="Ref conflict"),(status=413,description="Too large")));
endpoint!(
    create_branch,
    post,
    "/api/v1/projects/{id}/repository/branches",
    params(("id" = String, Path)),
    request_body = CreateRef,
    responses(
        (status = 200, body = RepositoryRef),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Ref conflict"),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    delete_branch,
    delete,
    "/api/v1/projects/{id}/repository/branches/{name}",
    params(("id" = String, Path), ("name" = String, Path)),
    responses(
        (status = 204, description = "Deleted"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Ref conflict"),
        (status = 413, description = "Too large")
    )
);
endpoint!(tags,get,"/api/v1/projects/{id}/repository/tags",params(("id"=String,Path),("cursor"=Option<String>,Query),("per_page"=Option<i64>,Query)),responses((status=200,body=[RepositoryRef]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Insufficient role"),(status=404,description="Not found"),(status=409,description="Ref conflict"),(status=413,description="Too large")));
endpoint!(
    create_tag,
    post,
    "/api/v1/projects/{id}/repository/tags",
    params(("id" = String, Path)),
    request_body = CreateRef,
    responses(
        (status = 200, body = RepositoryRef),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Ref conflict"),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    delete_tag,
    delete,
    "/api/v1/projects/{id}/repository/tags/{name}",
    params(("id" = String, Path), ("name" = String, Path)),
    responses(
        (status = 204, description = "Deleted"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Ref conflict"),
        (status = 413, description = "Too large")
    )
);
endpoint!(protected_refs,get,"/api/v1/projects/{id}/protected_refs",params(("id"=String,Path),("cursor"=Option<String>,Query),("per_page"=Option<i64>,Query)),responses((status=200,body=[ProtectedRef]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Insufficient role"),(status=404,description="Not found"),(status=409,description="Ref conflict"),(status=413,description="Too large")));
endpoint!(
    protect,
    post,
    "/api/v1/projects/{id}/protected_refs",
    params(("id" = String, Path)),
    request_body = Protection,
    responses(
        (status = 200, body = ProtectedRef),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Ref conflict"),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    change_protection,
    patch,
    "/api/v1/projects/{id}/protected_refs/{pid}",
    params(("id" = String, Path), ("pid" = i64, Path)),
    request_body = Protection,
    responses(
        (status = 200, body = ProtectedRef),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Ref conflict"),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    unprotect,
    delete,
    "/api/v1/projects/{id}/protected_refs/{pid}",
    params(("id" = String, Path), ("pid" = i64, Path)),
    responses(
        (status = 204, description = "Deleted"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Ref conflict"),
        (status = 413, description = "Too large")
    )
);

#[derive(OpenApi)]
#[openapi(
    paths(
        languages,
        tree_commits,
        summary,
        tree,
        file,
        raw_file,
        blame,
        commits,
        commit,
        commit_diff,
        commit_signature,
        compare,
        archive_zip,
        archive_tar,
        checksums,
        branches,
        create_branch,
        delete_branch,
        tags,
        create_tag,
        delete_tag,
        protected_refs,
        protect,
        change_protection,
        unprotect
    ),
    components(schemas(
        TreeEntry,
        TreeCommit,
        RepositorySummary,
        RepositoryFile,
        Commit,
        FileDiff,
        Comparison,
        BlameRange,
        Signature,
        RepositoryRef,
        CreateRef,
        Protection,
        ProtectedRef
    ))
)]
pub struct RepositoryApi;

endpoint!(languages,get,"/api/v1/projects/{id}/languages",params(("id"=String,Path)),responses((status=200,body=std::collections::BTreeMap<String,f64>),(status=401,description="Authentication required"),(status=404,description="Not found")));

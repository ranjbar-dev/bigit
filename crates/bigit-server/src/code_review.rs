//! HTTP contract for merge requests (M3): CRUD, versions, commits, changes and diffs,
//! diff discussions, approvals, mergeability, merge, rebase, applying suggestions,
//! closing issues and viewed files; plus Markdown uploads. Field names follow GitLab's
//! REST API where it has an equivalent. Discussions, notes and reactions reuse the
//! planning types.
use crate::planning::{
    AwardEmoji, CreateReaction, DiffPosition, Discussion, IssueReferences, Label, MilestoneRef,
    Note, NoteBody, Reaction, ResolveDiscussion, ToggleTask, UserRef,
};
use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, patch, post, put},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

/// The commits a diff compares: `base_sha..head_sha`, against target head `start_sha`.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DiffRefs {
    pub base_sha: String,
    pub head_sha: String,
    pub start_sha: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Reviewer {
    pub user: UserRef,
    /// `pending`, `reviewed` or `requested_changes`
    pub state: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeRequest {
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
    pub title: String,
    pub description: String,
    /// Sanitized HTML rendering of `description`.
    pub description_html: String,
    /// `opened`, `closed`, `merged` or `locked` (a merge is in progress)
    pub state: String,
    pub draft: bool,
    pub author: UserRef,
    pub assignees: Vec<UserRef>,
    pub reviewers: Vec<Reviewer>,
    pub labels: Vec<Label>,
    pub milestone: Option<MilestoneRef>,
    pub source_project_id: i64,
    pub source_branch: String,
    pub target_project_id: i64,
    pub target_branch: String,
    /// Source head of the latest version.
    pub sha: String,
    pub diff_refs: DiffRefs,
    /// Cached conflict check: `unchecked`, `checking`, `can_be_merged` or
    /// `cannot_be_merged`. See the mergeability endpoint for every check.
    pub merge_status: String,
    pub has_conflicts: bool,
    pub merge_commit_sha: Option<String>,
    pub squash: bool,
    pub should_remove_source_branch: bool,
    pub merged_by: Option<UserRef>,
    pub merged_at: Option<String>,
    pub closed_by: Option<UserRef>,
    pub closed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub user_notes_count: i64,
    pub upvotes: i64,
    pub downvotes: i64,
    /// Reactions grouped by emoji, in the order first used.
    pub award_emoji: Vec<AwardEmoji>,
    /// Every resolvable thread is resolved.
    pub blocking_discussions_resolved: bool,
    pub references: IssueReferences,
    /// "Merge when pipeline succeeds" is set. Always present in responses.
    #[serde(default)]
    pub merge_when_pipeline_succeeds: bool,
    /// Who set "merge when pipeline succeeds", or who merged (GitLab's `merge_user`).
    #[serde(default)]
    pub merge_user: Option<UserRef>,
    /// The newest pipeline for the head commit (merge request or source branch pipeline).
    #[serde(default)]
    pub head_pipeline: Option<HeadPipeline>,
}

/// The head pipeline of a merge request (GitLab's `head_pipeline`, abridged).
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HeadPipeline {
    pub id: i64,
    pub iid: i64,
    pub status: String,
    #[serde(rename = "ref")]
    pub ref_name: String,
    pub sha: String,
}

/// Counts for the list tabs, under the list's filters.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeRequestStatistics {
    pub all: i64,
    /// Open, including merge requests being merged (`locked`).
    pub opened: i64,
    pub merged: i64,
    pub closed: i64,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateMergeRequest {
    pub source_branch: String,
    pub target_branch: String,
    /// A `Draft:` prefix marks the merge request as a draft.
    pub title: String,
    pub description: Option<String>,
    /// Marks the merge request as a draft (adds the `Draft:` prefix).
    pub draft: Option<bool>,
    /// Label names. Developer+.
    pub labels: Option<Vec<String>>,
    pub assignee_ids: Option<Vec<i64>>,
    pub reviewer_ids: Option<Vec<i64>>,
    pub milestone_id: Option<i64>,
    pub squash: Option<bool>,
    pub remove_source_branch: Option<bool>,
}

#[derive(Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateMergeRequest {
    pub title: Option<String>,
    pub description: Option<String>,
    pub draft: Option<bool>,
    pub target_branch: Option<String>,
    /// `close` or `reopen`
    pub state_event: Option<String>,
    /// Replaces every label. Developer+ (as are labels, assignees, reviewers, milestone).
    pub labels: Option<Vec<String>>,
    pub add_labels: Option<Vec<String>>,
    pub remove_labels: Option<Vec<String>>,
    /// `[]` removes every assignee.
    pub assignee_ids: Option<Vec<i64>>,
    /// `[]` removes every reviewer.
    pub reviewer_ids: Option<Vec<i64>>,
    /// `0` removes the milestone.
    pub milestone_id: Option<i64>,
    pub squash: Option<bool>,
    pub remove_source_branch: Option<bool>,
}

/// One push to the source branch (and the state at creation).
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeRequestVersion {
    pub id: i64,
    pub head_commit_sha: String,
    pub base_commit_sha: String,
    pub start_commit_sha: String,
    pub commits_count: i32,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeRequestCommit {
    pub id: String,
    pub short_id: String,
    pub title: String,
    pub message: String,
    pub parent_ids: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    pub authored_date: String,
    pub committer_name: String,
    pub committer_email: String,
    pub committed_date: String,
    /// The active account owning `author_email` as a verified address; `null` when none
    /// matches and always `null` for anonymous viewers.
    #[serde(default)]
    pub author_user: Option<UserRef>,
    /// The active account owning `committer_email` as a verified address (as `author_user`).
    #[serde(default)]
    pub committer_user: Option<UserRef>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DiffLine {
    /// `context`, `new` (added) or `old` (removed)
    #[serde(rename = "type")]
    pub kind: String,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub text: String,
    /// The line has no trailing newline in its file.
    pub no_newline: bool,
    /// `<sha1(path)>_<old>_<new>`, used by diff note positions.
    pub line_code: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DiffHunk {
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    /// `@@ -a,b +c,d @@ section`
    pub header: String,
    pub lines: Vec<DiffLine>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DiffFile {
    pub old_path: String,
    pub new_path: String,
    /// `added`, `deleted`, `modified`, `renamed`, `copied` or `type_changed`
    pub status: String,
    pub new_file: bool,
    pub deleted_file: bool,
    pub renamed_file: bool,
    pub old_mode: String,
    pub new_mode: String,
    pub old_id: String,
    pub new_id: String,
    pub similarity: Option<u8>,
    pub additions: u32,
    pub deletions: u32,
    pub binary: bool,
    pub file_hash: String,
    /// Over the per-file limits: no hunks are returned.
    pub too_large: bool,
    /// Over the response budget: fetch the file with the single-file endpoint.
    pub collapsed: bool,
    pub submodule: bool,
    /// The viewer marked this file viewed and it has not changed since.
    pub viewed: bool,
    pub hunks: Vec<DiffHunk>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeRequestChanges {
    /// The version shown (`version_id`, default the latest).
    pub version_id: i64,
    /// The version compared against (`start_version_id`), or `null` for the merge base.
    pub start_version_id: Option<i64>,
    pub diff_refs: DiffRefs,
    pub files: Vec<DiffFile>,
    pub total_files: usize,
    /// More files changed than are listed.
    pub overflow: bool,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FileViewed {
    pub path: String,
    pub viewed: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FilesViewed {
    /// At most 100 files of the latest version.
    pub files: Vec<FileViewed>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateMergeRequestDiscussion {
    pub body: String,
    /// A line of a version diff; omit for a general thread.
    pub position: Option<DiffPosition>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Approver {
    pub user: UserRef,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Approvals {
    /// Enough valid approvals for every protection rule of the target branch.
    pub approved: bool,
    /// The highest `required_approvals` of the rules protecting the target branch.
    pub approvals_required: i64,
    pub approvals_left: i64,
    pub approved_by: Vec<Approver>,
    /// The viewer may approve (Developer+, not the author, not approved yet).
    pub user_can_approve: bool,
    pub user_has_approved: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeCheck {
    /// `not_open`, `draft_status`, `commits_status`, `conflict`, `need_rebase`,
    /// `discussions_not_resolved`, `not_approved` or `code_owner_approval`
    pub name: String,
    /// `success`, `failed` or `inactive`
    pub status: String,
    pub message: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Mergeability {
    pub checks: Vec<MergeCheck>,
    /// Every active check passed.
    pub mergeable: bool,
    /// `mergeable` or the name of the first failing check.
    pub detailed_merge_status: String,
    /// The viewer has merge access to the target branch.
    pub user_can_merge: bool,
    /// `merge`, `squash` or `ff`
    pub merge_method: String,
    /// `never`, `always`, `default_on` or `default_off`
    pub squash_option: String,
    /// The source head the checks apply to; pass it as `sha` when merging.
    pub sha: String,
    pub conflicts: Vec<String>,
    pub default_merge_commit_message: String,
    pub default_squash_commit_message: String,
}

#[derive(Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeInput {
    /// Squash (allowed by the project's squash option).
    pub squash: Option<bool>,
    pub merge_commit_message: Option<String>,
    pub squash_commit_message: Option<String>,
    pub should_remove_source_branch: Option<bool>,
    /// Only merge if the source head is still this commit (409 otherwise).
    pub sha: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RebaseResult {
    /// The new source head (unchanged when the source already contains the target).
    pub sha: String,
    pub rebased: bool,
}

#[derive(Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplySuggestion {
    pub commit_message: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplySuggestions {
    /// Diff notes whose suggestions to apply together (at most 100).
    pub note_ids: Vec<i64>,
    pub commit_message: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AppliedSuggestions {
    /// The commit created on the source branch.
    pub sha: String,
    pub note_ids: Vec<i64>,
}

/// An issue the merge request closes when merged into the default branch.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ClosingIssue {
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
    pub title: String,
    pub state: String,
    pub references: IssueReferences,
}

/// A stored attachment. Insert `markdown` into the text.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Upload {
    /// File name after sanitizing.
    pub alt: String,
    /// `/uploads/<secret>/<name>` as written in Markdown.
    pub url: String,
    /// Where the file is served: `/-/uploads/<project_id>/<secret>/<name>`.
    pub full_path: String,
    /// `![name](url)` for PNG, JPEG, GIF and WebP images, `[name](url)` otherwise.
    pub markdown: String,
    pub size: i64,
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

endpoint!(merge_requests,get,"/api/v1/projects/{id}/merge_requests",params(("id"=String,Path),("state"=Option<String>,Query,description="opened, closed, merged, locked or all"),("labels"=Option<String>,Query,description="Comma-separated label names (all must match), None or Any"),("milestone"=Option<String>,Query,description="Milestone title, None or Any"),("author_id"=Option<i64>,Query),("author_username"=Option<String>,Query),("assignee_id"=Option<String>,Query,description="User ID, None or Any"),("assignee_username"=Option<String>,Query),("reviewer_id"=Option<String>,Query,description="User ID, None or Any"),("reviewer_username"=Option<String>,Query),("draft"=Option<bool>,Query),("source_branch"=Option<String>,Query),("target_branch"=Option<String>,Query),("search"=Option<String>,Query,description="Matches title and description"),("order_by"=Option<String>,Query,description="created_at (default) or updated_at"),("sort"=Option<String>,Query,description="desc (default) or asc"),("cursor"=Option<String>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[MergeRequest]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(merge_request_statistics,get,"/api/v1/projects/{id}/merge_requests_statistics",params(("id"=String,Path),("labels"=Option<String>,Query),("milestone"=Option<String>,Query),("author_id"=Option<i64>,Query),("author_username"=Option<String>,Query),("assignee_id"=Option<String>,Query),("assignee_username"=Option<String>,Query),("reviewer_id"=Option<String>,Query),("reviewer_username"=Option<String>,Query),("draft"=Option<bool>,Query),("source_branch"=Option<String>,Query),("target_branch"=Option<String>,Query),("search"=Option<String>,Query)),responses((status=200,body=MergeRequestStatistics),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(group_merge_request_statistics,get,"/api/v1/groups/{id}/merge_requests_statistics",params(("id"=String,Path),("labels"=Option<String>,Query),("milestone"=Option<String>,Query),("author_id"=Option<i64>,Query),("author_username"=Option<String>,Query),("assignee_id"=Option<String>,Query),("assignee_username"=Option<String>,Query),("reviewer_id"=Option<String>,Query),("reviewer_username"=Option<String>,Query),("draft"=Option<bool>,Query),("source_branch"=Option<String>,Query),("target_branch"=Option<String>,Query),("search"=Option<String>,Query)),responses((status=200,body=MergeRequestStatistics,description="Counts over the merge requests the caller can read in the group and its subgroups"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(group_merge_requests,get,"/api/v1/groups/{id}/merge_requests",params(("id"=String,Path),("state"=Option<String>,Query,description="opened, closed, merged, locked or all"),("labels"=Option<String>,Query,description="Comma-separated label names (all must match), None or Any"),("milestone"=Option<String>,Query,description="Milestone title, None or Any"),("author_id"=Option<i64>,Query),("author_username"=Option<String>,Query),("assignee_id"=Option<String>,Query,description="User ID, None or Any"),("assignee_username"=Option<String>,Query),("reviewer_id"=Option<String>,Query,description="User ID, None or Any"),("reviewer_username"=Option<String>,Query),("draft"=Option<bool>,Query),("source_branch"=Option<String>,Query),("target_branch"=Option<String>,Query),("search"=Option<String>,Query,description="Matches title and description"),("order_by"=Option<String>,Query,description="created_at (default) or updated_at"),("sort"=Option<String>,Query,description="desc (default) or asc"),("cursor"=Option<String>,Query,description="X-Next-Cursor of the previous page"),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[MergeRequest],description="Merge requests of the projects in the group and its subgroups that the caller can read"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    create_merge_request,
    post,
    "/api/v1/projects/{id}/merge_requests",
    params(("id" = String, Path)),
    request_body = CreateMergeRequest,
    responses(
        (status = 200, body = MergeRequest),
        (
            status = 400,
            description = "Invalid input or a branch does not exist"
        ),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Developer role required"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "An open merge request exists for these branches, or archived project"
        ),
        (
            status = 429,
            description = "Too many merge requests created"
        )
    )
);
endpoint!(
    merge_request,
    get,
    "/api/v1/projects/{id}/merge_requests/{iid}",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = MergeRequest),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    update_merge_request,
    patch,
    "/api/v1/projects/{id}/merge_requests/{iid}",
    params(("id" = String, Path), ("iid" = i64, Path)),
    request_body = UpdateMergeRequest,
    responses(
        (status = 200, body = MergeRequest),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Not permitted"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description =
                "Conflicting state, open merge request for the branches, or archived project"
        )
    )
);
endpoint!(
    merge_request_versions,
    get,
    "/api/v1/projects/{id}/merge_requests/{iid}/versions",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = [MergeRequestVersion]),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(merge_request_commits,get,"/api/v1/projects/{id}/merge_requests/{iid}/commits",params(("id"=String,Path),("iid"=i64,Path),("cursor"=Option<String>,Query,description="X-Next-Cursor of the previous page"),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[MergeRequestCommit]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(merge_request_changes,get,"/api/v1/projects/{id}/merge_requests/{iid}/changes",params(("id"=String,Path),("iid"=i64,Path),("version_id"=Option<i64>,Query,description="Default: the latest version"),("start_version_id"=Option<i64>,Query,description="Compare with an older version instead of the merge base")),responses((status=200,body=MergeRequestChanges),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found"),(status=422,description="Diff too large")));
endpoint!(merge_request_diff_file,get,"/api/v1/projects/{id}/merge_requests/{iid}/changes/file",params(("id"=String,Path),("iid"=i64,Path),("old_path"=String,Query),("new_path"=String,Query),("version_id"=Option<i64>,Query),("start_version_id"=Option<i64>,Query)),responses((status=200,body=DiffFile),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(merge_request_raw_diffs,get,"/api/v1/projects/{id}/merge_requests/{iid}/raw_diffs",params(("id"=String,Path),("iid"=i64,Path),("version_id"=Option<i64>,Query)),responses((status=200,body=String,content_type="text/plain"),(status=401,description="Authentication required"),(status=404,description="Not found"),(status=422,description="Patch too large")));
endpoint!(
    merge_request_files_viewed,
    put,
    "/api/v1/projects/{id}/merge_requests/{iid}/files_viewed",
    params(("id" = String, Path), ("iid" = i64, Path)),
    request_body = FilesViewed,
    responses(
        (status = 204, description = "Saved"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    merge_request_approvals,
    get,
    "/api/v1/projects/{id}/merge_requests/{iid}/approvals",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = Approvals),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(approve_merge_request,post,"/api/v1/projects/{id}/merge_requests/{iid}/approve",params(("id"=String,Path),("iid"=i64,Path),("sha"=Option<String>,Query,description="Only approve this source head (409 otherwise)")),responses((status=200,body=Approvals),(status=401,description="Authentication required"),(status=403,description="Not permitted (authors cannot approve)"),(status=404,description="Not found"),(status=409,description="Already approved, head changed, merge request not open, or archived project")));
endpoint!(
    unapprove_merge_request,
    post,
    "/api/v1/projects/{id}/merge_requests/{iid}/unapprove",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = Approvals),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found or not approved"),
        (
            status = 409,
            description = "Merge request not open, or archived project"
        )
    )
);
endpoint!(
    merge_request_mergeability,
    get,
    "/api/v1/projects/{id}/merge_requests/{iid}/mergeability",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = Mergeability),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    merge_merge_request,
    put,
    "/api/v1/projects/{id}/merge_requests/{iid}/merge",
    params(("id" = String, Path), ("iid" = i64, Path)),
    request_body = MergeInput,
    responses(
        (status = 200, body = MergeRequest),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description =
                "No merge access to the target branch, or the protected-branch policy refused"
        ),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "The source moved (sha mismatch), another merge is in progress, or archived project"
        ),
        (
            status = 422,
            description = "Not mergeable: see the mergeability checks"
        )
    )
);
endpoint!(
    rebase_merge_request,
    post,
    "/api/v1/projects/{id}/merge_requests/{iid}/rebase",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = RebaseResult),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "No push access to the source branch"
        ),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Conflict, the source moved, or archived project"
        ),
        (
            status = 422,
            description = "Too many commits or unrelated histories"
        )
    )
);
endpoint!(
    merge_request_closes_issues,
    get,
    "/api/v1/projects/{id}/merge_requests/{iid}/closes_issues",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = [ClosingIssue]),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(merge_request_discussions,get,"/api/v1/projects/{id}/merge_requests/{iid}/discussions",params(("id"=String,Path),("iid"=i64,Path),("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[Discussion]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    create_merge_request_discussion,
    post,
    "/api/v1/projects/{id}/merge_requests/{iid}/discussions",
    params(("id" = String, Path), ("iid" = i64, Path)),
    request_body = CreateMergeRequestDiscussion,
    responses(
        (status = 200, body = Discussion),
        (
            status = 400,
            description = "Invalid input or a position not in the version diff"
        ),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project"),
        (status = 429, description = "Too many notes created")
    )
);
endpoint!(
    create_merge_request_note,
    post,
    "/api/v1/projects/{id}/merge_requests/{iid}/notes",
    params(("id" = String, Path), ("iid" = i64, Path)),
    request_body = NoteBody,
    responses(
        (status = 200, body = Note),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project"),
        (status = 429, description = "Too many notes created")
    )
);
endpoint!(
    reply_merge_request_discussion,
    post,
    "/api/v1/projects/{id}/merge_requests/{iid}/discussions/{discussion_id}/notes",
    params(
        ("id" = String, Path),
        ("iid" = i64, Path),
        ("discussion_id" = i64, Path)
    ),
    request_body = NoteBody,
    responses(
        (status = 200, body = Note),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project"),
        (status = 429, description = "Too many notes created")
    )
);
endpoint!(
    update_merge_request_note,
    patch,
    "/api/v1/projects/{id}/merge_requests/{iid}/notes/{note_id}",
    params(
        ("id" = String, Path),
        ("iid" = i64, Path),
        ("note_id" = i64, Path)
    ),
    request_body = NoteBody,
    responses(
        (status = 200, body = Note),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Not permitted"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    delete_merge_request_note,
    delete,
    "/api/v1/projects/{id}/merge_requests/{iid}/notes/{note_id}",
    params(
        ("id" = String, Path),
        ("iid" = i64, Path),
        ("note_id" = i64, Path)
    ),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Not permitted"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    resolve_merge_request_discussion,
    put,
    "/api/v1/projects/{id}/merge_requests/{iid}/discussions/{discussion_id}/resolve",
    params(
        ("id" = String, Path),
        ("iid" = i64, Path),
        ("discussion_id" = i64, Path)
    ),
    request_body = ResolveDiscussion,
    responses(
        (status = 200, body = Discussion),
        (status = 400, description = "Not resolvable"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Not permitted"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    apply_suggestion,
    post,
    "/api/v1/projects/{id}/merge_requests/{iid}/suggestions/{note_id}/apply",
    params(
        ("id" = String, Path),
        ("iid" = i64, Path),
        ("note_id" = i64, Path)
    ),
    request_body = ApplySuggestion,
    responses(
        (status = 200, body = AppliedSuggestions),
        (status = 400, description = "Invalid input or no suggestion"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "No push access to the source branch"
        ),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description =
                "Suggestion outdated or already applied, the source moved, or archived project"
        )
    )
);
endpoint!(
    apply_suggestions,
    post,
    "/api/v1/projects/{id}/merge_requests/{iid}/suggestions/batch_apply",
    params(("id" = String, Path), ("iid" = i64, Path)),
    request_body = ApplySuggestions,
    responses(
        (status = 200, body = AppliedSuggestions),
        (status = 400, description = "Invalid input or no suggestion"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "No push access to the source branch"
        ),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "A suggestion is outdated or already applied, the source moved, or archived project"
        )
    )
);
endpoint!(merge_request_reactions,get,"/api/v1/projects/{id}/merge_requests/{iid}/reactions",params(("id"=String,Path),("iid"=i64,Path),("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[Reaction]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    add_merge_request_reaction,
    post,
    "/api/v1/projects/{id}/merge_requests/{iid}/reactions",
    params(("id" = String, Path), ("iid" = i64, Path)),
    request_body = CreateReaction,
    responses(
        (status = 200, body = Reaction),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Already reacted, or archived project"
        ),
        (status = 429, description = "Too many reactions")
    )
);
endpoint!(
    remove_merge_request_reaction,
    delete,
    "/api/v1/projects/{id}/merge_requests/{iid}/reactions",
    params(
        ("id" = String, Path),
        ("iid" = i64, Path),
        ("name" = String, Query)
    ),
    responses(
        (status = 204, description = "Removed"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(merge_request_note_reactions,get,"/api/v1/projects/{id}/merge_requests/{iid}/notes/{note_id}/reactions",params(("id"=String,Path),("iid"=i64,Path),("note_id"=i64,Path),("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[Reaction]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    add_merge_request_note_reaction,
    post,
    "/api/v1/projects/{id}/merge_requests/{iid}/notes/{note_id}/reactions",
    params(
        ("id" = String, Path),
        ("iid" = i64, Path),
        ("note_id" = i64, Path)
    ),
    request_body = CreateReaction,
    responses(
        (status = 200, body = Reaction),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Already reacted, or archived project"
        ),
        (status = 429, description = "Too many reactions")
    )
);
endpoint!(
    remove_merge_request_note_reaction,
    delete,
    "/api/v1/projects/{id}/merge_requests/{iid}/notes/{note_id}/reactions",
    params(
        ("id" = String, Path),
        ("iid" = i64, Path),
        ("note_id" = i64, Path),
        ("name" = String, Query)
    ),
    responses(
        (status = 204, description = "Removed"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    toggle_merge_request_task,
    put,
    "/api/v1/projects/{id}/merge_requests/{iid}/tasks",
    params(("id" = String, Path), ("iid" = i64, Path)),
    request_body = ToggleTask,
    responses(
        (status = 200, body = MergeRequest),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Cannot edit this merge request"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "The description changed, or archived project"
        ),
        (status = 422, description = "No task item at this index")
    )
);
endpoint!(
    toggle_merge_request_note_task,
    put,
    "/api/v1/projects/{id}/merge_requests/{iid}/notes/{note_id}/tasks",
    params(
        ("id" = String, Path),
        ("iid" = i64, Path),
        ("note_id" = i64, Path)
    ),
    request_body = ToggleTask,
    responses(
        (status = 200, body = Note),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Cannot edit this note"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "The note changed, or archived project"
        ),
        (status = 422, description = "No task item at this index")
    )
);
endpoint!(create_upload,post,"/api/v1/projects/{id}/uploads",params(("id"=String,Path),("filename"=String,Query,description="Original file name (sanitized; the content type is sniffed)")),request_body(content=Vec<u8>,content_type="application/octet-stream"),responses((status=200,body=Upload),(status=400,description="Invalid input or empty file"),(status=401,description="Authentication required"),(status=404,description="Not found"),(status=409,description="Archived project"),(status=413,description="Over 10 MiB"),(status=429,description="Too many uploads")));

#[derive(OpenApi)]
#[openapi(
    paths(
        merge_requests,
        merge_request_statistics,
        group_merge_requests,
        group_merge_request_statistics,
        create_merge_request,
        merge_request,
        update_merge_request,
        merge_request_versions,
        merge_request_commits,
        merge_request_changes,
        merge_request_diff_file,
        merge_request_raw_diffs,
        merge_request_files_viewed,
        merge_request_approvals,
        approve_merge_request,
        unapprove_merge_request,
        merge_request_mergeability,
        merge_merge_request,
        rebase_merge_request,
        merge_request_closes_issues,
        merge_request_discussions,
        create_merge_request_discussion,
        create_merge_request_note,
        reply_merge_request_discussion,
        update_merge_request_note,
        delete_merge_request_note,
        resolve_merge_request_discussion,
        apply_suggestion,
        apply_suggestions,
        merge_request_reactions,
        add_merge_request_reaction,
        remove_merge_request_reaction,
        merge_request_note_reactions,
        add_merge_request_note_reaction,
        remove_merge_request_note_reaction,
        toggle_merge_request_task,
        toggle_merge_request_note_task,
        create_upload
    ),
    components(schemas(
        DiffRefs,
        Reviewer,
        MergeRequest,
        HeadPipeline,
        MergeRequestStatistics,
        CreateMergeRequest,
        UpdateMergeRequest,
        MergeRequestVersion,
        MergeRequestCommit,
        DiffLine,
        DiffHunk,
        DiffFile,
        MergeRequestChanges,
        FileViewed,
        FilesViewed,
        CreateMergeRequestDiscussion,
        Approver,
        Approvals,
        MergeCheck,
        Mergeability,
        MergeInput,
        RebaseResult,
        ApplySuggestion,
        ApplySuggestions,
        AppliedSuggestions,
        ClosingIssue,
        Upload
    ))
)]
pub struct MergeRequestApi;

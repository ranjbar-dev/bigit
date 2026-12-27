//! The permissions a token can hold and the tools they unlock. Each tool is one operation
//! of the REST API, so its rules (roles, protected branches, rate limits, validation) are
//! the API's own.
use axum::http::Method;
use serde_json::{Map, Value, json};

pub(super) struct Permission {
    pub key: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    /// Whether it allows changes.
    pub write: bool,
}

const fn permission(
    key: &'static str,
    group: &'static str,
    label: &'static str,
    write: bool,
) -> Permission {
    Permission {
        key,
        group,
        label,
        write,
    }
}

/// Every permission, in display order. Keys are never reused or renamed.
pub(super) const PERMISSIONS: &[Permission] = &[
    permission(
        "projects:read",
        "Projects",
        "List projects, groups, members and people",
        false,
    ),
    permission(
        "repository:read",
        "Repository",
        "Read files, commits, branches, tags and releases, and search code",
        false,
    ),
    permission(
        "repository:write",
        "Repository",
        "Commit files, create and delete branches, create tags and releases",
        true,
    ),
    permission(
        "issues:read",
        "Issues",
        "Read issues, comments, labels and milestones",
        false,
    ),
    permission(
        "issues:write",
        "Issues",
        "Create and edit issues, and comment on them",
        true,
    ),
    permission(
        "merge_requests:read",
        "Merge requests",
        "Read merge requests, changes and comments",
        false,
    ),
    permission(
        "merge_requests:write",
        "Merge requests",
        "Create and edit merge requests, and comment on them",
        true,
    ),
    permission(
        "merge_requests:merge",
        "Merge requests",
        "Approve and merge",
        true,
    ),
    permission(
        "pipelines:read",
        "CI/CD",
        "Read pipelines, jobs and job logs, and check CI files",
        false,
    ),
    permission(
        "pipelines:write",
        "CI/CD",
        "Run, retry and cancel pipelines and jobs, including manual deployments",
        true,
    ),
    permission(
        "variables:read",
        "CI/CD",
        "List CI/CD variables of projects and groups (never their values)",
        false,
    ),
    permission(
        "variables:write",
        "CI/CD",
        "Create, change and delete CI/CD variables of projects and groups",
        true,
    ),
    permission("wiki:read", "Wiki", "Read wiki pages", false),
    permission("wiki:write", "Wiki", "Create and edit wiki pages", true),
];

/// Where an argument goes in the API request.
#[derive(Clone, Copy, PartialEq)]
enum At {
    Path,
    Query,
    Body,
}
#[derive(Clone, Copy)]
enum Kind {
    Text,
    Integer,
    Flag,
    Texts,
    Integers,
    /// File changes of one commit.
    Actions,
    /// Pipeline variables.
    Variables,
}

struct Arg {
    name: &'static str,
    /// The API's name for it.
    api: &'static str,
    at: At,
    kind: Kind,
    required: bool,
    about: &'static str,
}

const fn arg(at: At, kind: Kind, name: &'static str, required: bool, about: &'static str) -> Arg {
    Arg {
        name,
        api: name,
        at,
        kind,
        required,
        about,
    }
}
const PROJECT: Arg = Arg {
    name: "project",
    api: "id",
    at: At::Path,
    kind: Kind::Text,
    required: true,
    about: "Project ID or full path, such as `group/app`",
};
const GROUP: Arg = Arg {
    name: "group",
    about: "Group ID or full path, such as `group/subgroup`",
    ..PROJECT
};
const fn path(kind: Kind, name: &'static str, about: &'static str) -> Arg {
    arg(At::Path, kind, name, true, about)
}
const fn query(kind: Kind, name: &'static str, about: &'static str) -> Arg {
    arg(At::Query, kind, name, false, about)
}
const fn body(kind: Kind, name: &'static str, about: &'static str) -> Arg {
    arg(At::Body, kind, name, false, about)
}
const fn need(at: At, kind: Kind, name: &'static str, about: &'static str) -> Arg {
    arg(at, kind, name, true, about)
}
const IID: Arg = path(
    Kind::Integer,
    "iid",
    "Number within the project, as in `#12` or `!12`",
);
const PIPELINE: Arg = path(Kind::Integer, "pipeline_id", "Pipeline ID");
const JOB: Arg = path(Kind::Integer, "job_id", "Job ID");
const KEY: Arg = path(Kind::Text, "key", "Variable key");
const AFTER: Arg = Arg {
    api: "after",
    ..query(
        Kind::Integer,
        "cursor",
        "`next_cursor` of the previous page",
    )
};
/// Which of the variables with one key is meant.
const SCOPE: Arg = query(
    Kind::Text,
    "environment_scope",
    "Its environment scope, exactly as listed (default: `*`)",
);
const NEW_SCOPE: Arg = Arg {
    api: "environment_scope",
    ..body(Kind::Text, "new_environment_scope", "New environment scope")
};
const REF: Arg = query(
    Kind::Text,
    "ref",
    "Branch, tag or commit SHA (default: the default branch)",
);
const CURSOR: Arg = query(Kind::Text, "cursor", "`next_cursor` of the previous page");
const PER_PAGE: Arg = query(Kind::Integer, "per_page", "Entries per page, at most 100");
const SEARCH: Arg = need(At::Query, Kind::Text, "search", "Words and \"phrases\"");
const IN_PROJECT: Arg = query(
    Kind::Text,
    "project_id",
    "Search only this project (ID or full path)",
);
const PAGE: Arg = query(Kind::Integer, "page", "Page number, from 1");

/// How a tool's answer is prepared.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Answer {
    Json,
    /// A repository file: its content is decoded.
    File,
    /// A job log: the end of it, without colour codes.
    Log,
}

pub(super) struct Tool {
    pub name: &'static str,
    pub permission: &'static str,
    pub about: &'static str,
    pub method: Method,
    pub answer: Answer,
    template: &'static str,
    fixed: &'static [(&'static str, &'static str)],
    args: &'static [Arg],
}

macro_rules! tools {
    ($($name:literal $permission:literal $method:ident $template:literal $([$($fixed:tt)*])? $($answer:ident)? $about:literal => $args:expr;)*) => {
        pub(super) static TOOLS: &[Tool] = &[$(Tool {
            name: $name,
            permission: $permission,
            about: $about,
            method: Method::$method,
            answer: tools!(@answer $($answer)?),
            template: $template,
            fixed: &[$($($fixed)*)?],
            args: $args,
        }),*];
    };
    (@answer) => { Answer::Json };
    (@answer $a:ident) => { Answer::$a };
}

tools! {
    "list_projects" "projects:read" GET "/projects" "List the projects you can access." => &[query(Kind::Integer, "cursor", "`next_cursor` of the previous page"), PER_PAGE];
    "get_project" "projects:read" GET "/projects/{id}" "Get one project: default branch, visibility, your access level and merge settings." => &[PROJECT];
    "search_projects" "projects:read" GET "/search" [("scope", "projects")] "Search projects by name or path." => &[SEARCH, PAGE, PER_PAGE];
    "list_groups" "projects:read" GET "/groups" "List the groups you can access." => &[query(Kind::Integer, "cursor", "`next_cursor` of the previous page"), PER_PAGE];
    "list_project_members" "projects:read" GET "/projects/{id}/members/all" "List the members of a project, including inherited ones. Use it to find user IDs." => &[PROJECT, query(Kind::Text, "search", "Part of a username or name"), PER_PAGE];
    "search_users" "projects:read" GET "/users" "Find people by the start of their username or name." => &[query(Kind::Text, "search", "Start of a username or name"), PER_PAGE];

    "list_files" "repository:read" GET "/projects/{id}/repository/tree" "List files and directories of a repository." => &[PROJECT, REF, query(Kind::Text, "path", "Directory (default: the root)"), query(Kind::Flag, "recursive", "Include subdirectories"), CURSOR, PER_PAGE];
    "get_file" "repository:read" GET "/projects/{id}/repository/files/{path}" File "Read a file from a repository (up to 1 MiB)." => &[PROJECT, path(Kind::Text, "path", "File path from the repository root"), REF];
    "blame_file" "repository:read" GET "/projects/{id}/repository/blame/{path}" "Show which commit last changed each line of a file." => &[PROJECT, path(Kind::Text, "path", "File path"), REF, CURSOR, PER_PAGE];
    "search_code" "repository:read" GET "/search" [("scope", "blobs")] "Search code on default branches. Supports `filename:`, `path:`, `extension:` and `lang:`." => &[SEARCH, IN_PROJECT, PAGE, PER_PAGE];
    "list_commits" "repository:read" GET "/projects/{id}/repository/commits" "List commits, newest first." => &[PROJECT, REF, query(Kind::Text, "path", "Only commits that changed this path"), query(Kind::Text, "since", "RFC 3339 time"), query(Kind::Text, "until", "RFC 3339 time"), CURSOR, PER_PAGE];
    "get_commit" "repository:read" GET "/projects/{id}/repository/commits/{sha}" "Get one commit." => &[PROJECT, path(Kind::Text, "sha", "Commit SHA, branch or tag")];
    "get_commit_diff" "repository:read" GET "/projects/{id}/repository/commits/{sha}/diff" "Get the changes of a commit." => &[PROJECT, path(Kind::Text, "sha", "Commit SHA")];
    "compare_refs" "repository:read" GET "/projects/{id}/repository/compare" "Compare two branches, tags or commits: commits and changes." => &[PROJECT, need(At::Query, Kind::Text, "from", "Base"), need(At::Query, Kind::Text, "to", "Head")];
    "list_branches" "repository:read" GET "/projects/{id}/repository/branches" "List branches." => &[PROJECT, CURSOR, PER_PAGE];
    "list_tags" "repository:read" GET "/projects/{id}/repository/tags" "List tags." => &[PROJECT, CURSOR, PER_PAGE];
    "list_releases" "repository:read" GET "/projects/{id}/releases" "List releases." => &[PROJECT, CURSOR, PER_PAGE];

    "create_branch" "repository:write" POST "/projects/{id}/repository/branches" "Create a branch." => &[PROJECT, need(At::Body, Kind::Text, "name", "New branch name"), need(At::Body, Kind::Text, "ref_name", "Branch, tag or SHA to start from")];
    "delete_branch" "repository:write" DELETE "/projects/{id}/repository/branches/{name}" "Delete a branch." => &[PROJECT, path(Kind::Text, "name", "Branch name")];
    "commit_files" "repository:write" POST "/projects/{id}/repository/commits" "Commit changes to one or more files on a branch, as you. Set `start_branch` to create the branch. A push may start a pipeline." => &[PROJECT, need(At::Body, Kind::Text, "branch", "Branch to commit to"), body(Kind::Text, "start_branch", "Create `branch` from this branch"), need(At::Body, Kind::Text, "commit_message", "Commit message"), need(At::Body, Kind::Actions, "actions", "File changes (1 to 100)")];
    "create_tag" "repository:write" POST "/projects/{id}/repository/tags" "Create a tag." => &[PROJECT, need(At::Body, Kind::Text, "name", "Tag name"), need(At::Body, Kind::Text, "ref_name", "Branch or SHA to tag")];
    "create_release" "repository:write" POST "/projects/{id}/releases" "Create a release for a tag." => &[PROJECT, need(At::Body, Kind::Text, "tag_name", "Tag (created from `ref` if missing)"), body(Kind::Text, "ref", "Branch or SHA for a new tag"), body(Kind::Text, "name", "Release title"), body(Kind::Text, "description", "Release notes in Markdown")];

    "list_issues" "issues:read" GET "/projects/{id}/issues" "List and filter issues of a project." => &[PROJECT, query(Kind::Text, "state", "`opened`, `closed` or `all`"), query(Kind::Text, "labels", "Comma-separated label names"), query(Kind::Text, "milestone", "Milestone title"), query(Kind::Text, "assignee_username", "Assignee"), query(Kind::Text, "author_username", "Author"), query(Kind::Text, "search", "Text in title or description"), CURSOR, PER_PAGE];
    "search_issues" "issues:read" GET "/search" [("scope", "issues")] "Search issues in all your projects." => &[SEARCH, IN_PROJECT, PAGE, PER_PAGE];
    "get_issue" "issues:read" GET "/projects/{id}/issues/{iid}" "Get one issue with its description." => &[PROJECT, IID];
    "list_issue_comments" "issues:read" GET "/projects/{id}/issues/{iid}/discussions" "Read the comments of an issue." => &[PROJECT, IID, query(Kind::Integer, "cursor", "`next_cursor` of the previous page"), PER_PAGE];
    "list_labels" "issues:read" GET "/projects/{id}/labels" "List the labels of a project." => &[PROJECT, query(Kind::Text, "search", "Part of a label name"), PER_PAGE];
    "list_milestones" "issues:read" GET "/projects/{id}/milestones" "List the milestones of a project." => &[PROJECT, query(Kind::Text, "state", "`active` or `closed`"), PER_PAGE];
    "create_issue" "issues:write" POST "/projects/{id}/issues" "Create an issue." => &[PROJECT, need(At::Body, Kind::Text, "title", "Title"), body(Kind::Text, "description", "Description in Markdown"), body(Kind::Texts, "labels", "Label names"), body(Kind::Integers, "assignee_ids", "User IDs"), body(Kind::Integer, "milestone_id", "Milestone ID"), body(Kind::Text, "due_date", "YYYY-MM-DD"), body(Kind::Flag, "confidential", "Visible to project members only")];
    "update_issue" "issues:write" PATCH "/projects/{id}/issues/{iid}" "Edit, close or reopen an issue. Only the given fields change." => &[PROJECT, IID, body(Kind::Text, "title", "Title"), body(Kind::Text, "description", "Description in Markdown"), body(Kind::Text, "state_event", "`close` or `reopen`"), body(Kind::Texts, "add_labels", "Label names to add"), body(Kind::Texts, "remove_labels", "Label names to remove"), body(Kind::Integers, "assignee_ids", "User IDs (replaces the assignees)"), body(Kind::Integer, "milestone_id", "Milestone ID"), body(Kind::Text, "due_date", "YYYY-MM-DD")];
    "comment_on_issue" "issues:write" POST "/projects/{id}/issues/{iid}/notes" "Comment on an issue." => &[PROJECT, IID, need(At::Body, Kind::Text, "body", "Comment in Markdown")];

    "list_merge_requests" "merge_requests:read" GET "/projects/{id}/merge_requests" "List and filter merge requests of a project." => &[PROJECT, query(Kind::Text, "state", "`opened`, `closed`, `merged` or `all`"), query(Kind::Text, "labels", "Comma-separated label names"), query(Kind::Text, "author_username", "Author"), query(Kind::Text, "assignee_username", "Assignee"), query(Kind::Text, "reviewer_username", "Reviewer"), query(Kind::Text, "source_branch", "Source branch"), query(Kind::Text, "target_branch", "Target branch"), query(Kind::Text, "search", "Text in title or description"), CURSOR, PER_PAGE];
    "search_merge_requests" "merge_requests:read" GET "/search" [("scope", "merge_requests")] "Search merge requests in all your projects." => &[SEARCH, IN_PROJECT, PAGE, PER_PAGE];
    "get_merge_request" "merge_requests:read" GET "/projects/{id}/merge_requests/{iid}" "Get one merge request with its description." => &[PROJECT, IID];
    "get_merge_request_changes" "merge_requests:read" GET "/projects/{id}/merge_requests/{iid}/changes" "Get the changed files and diffs of a merge request." => &[PROJECT, IID];
    "list_merge_request_commits" "merge_requests:read" GET "/projects/{id}/merge_requests/{iid}/commits" "List the commits of a merge request." => &[PROJECT, IID, CURSOR, PER_PAGE];
    "list_merge_request_comments" "merge_requests:read" GET "/projects/{id}/merge_requests/{iid}/discussions" "Read the comments and review threads of a merge request." => &[PROJECT, IID, query(Kind::Integer, "cursor", "`next_cursor` of the previous page"), PER_PAGE];
    "get_mergeability" "merge_requests:read" GET "/projects/{id}/merge_requests/{iid}/mergeability" "Check whether a merge request can be merged, and what blocks it." => &[PROJECT, IID];
    "create_merge_request" "merge_requests:write" POST "/projects/{id}/merge_requests" "Create a merge request." => &[PROJECT, need(At::Body, Kind::Text, "source_branch", "Branch with the changes"), need(At::Body, Kind::Text, "target_branch", "Branch to merge into"), need(At::Body, Kind::Text, "title", "Title"), body(Kind::Text, "description", "Description in Markdown"), body(Kind::Flag, "draft", "Mark as draft"), body(Kind::Texts, "labels", "Label names"), body(Kind::Integers, "assignee_ids", "User IDs"), body(Kind::Integers, "reviewer_ids", "User IDs")];
    "update_merge_request" "merge_requests:write" PATCH "/projects/{id}/merge_requests/{iid}" "Edit, close or reopen a merge request. Only the given fields change." => &[PROJECT, IID, body(Kind::Text, "title", "Title"), body(Kind::Text, "description", "Description in Markdown"), body(Kind::Text, "state_event", "`close` or `reopen`"), body(Kind::Flag, "draft", "Mark as draft or ready"), body(Kind::Text, "target_branch", "Branch to merge into"), body(Kind::Texts, "add_labels", "Label names to add"), body(Kind::Texts, "remove_labels", "Label names to remove"), body(Kind::Integers, "assignee_ids", "User IDs (replaces the assignees)"), body(Kind::Integers, "reviewer_ids", "User IDs (replaces the reviewers)")];
    "comment_on_merge_request" "merge_requests:write" POST "/projects/{id}/merge_requests/{iid}/notes" "Comment on a merge request." => &[PROJECT, IID, need(At::Body, Kind::Text, "body", "Comment in Markdown")];
    "approve_merge_request" "merge_requests:merge" POST "/projects/{id}/merge_requests/{iid}/approve" "Approve a merge request, as you." => &[PROJECT, IID, query(Kind::Text, "sha", "Only approve if this is still the head commit")];
    "merge_merge_request" "merge_requests:merge" PUT "/projects/{id}/merge_requests/{iid}/merge" "Merge a merge request, as you." => &[PROJECT, IID, body(Kind::Text, "sha", "Only merge if this is still the head commit"), body(Kind::Flag, "squash", "Squash the commits"), body(Kind::Flag, "should_remove_source_branch", "Delete the source branch"), body(Kind::Text, "merge_commit_message", "Merge commit message")];

    "list_pipelines" "pipelines:read" GET "/projects/{id}/pipelines" "List pipelines, newest first." => &[PROJECT, query(Kind::Text, "status", "Such as `running`, `success` or `failed`"), query(Kind::Text, "ref", "Branch or tag"), query(Kind::Text, "sha", "Commit SHA"), query(Kind::Integer, "before", "Only pipelines with a smaller ID (for the next page)"), PER_PAGE];
    "get_pipeline" "pipelines:read" GET "/projects/{id}/pipelines/{pipeline_id}" "Get one pipeline." => &[PROJECT, PIPELINE];
    "list_pipeline_jobs" "pipelines:read" GET "/projects/{id}/pipelines/{pipeline_id}/jobs" "List the jobs of a pipeline with their status." => &[PROJECT, PIPELINE];
    "get_job" "pipelines:read" GET "/projects/{id}/jobs/{job_id}" "Get one job." => &[PROJECT, JOB];
    "get_job_log" "pipelines:read" GET "/projects/{id}/jobs/{job_id}/trace" Log "Read the end of a job log, for example to see why a job failed." => &[PROJECT, JOB, query(Kind::Integer, "limit", "Bytes from the end (default 50000, at most 200000)")];
    "check_ci_config" "pipelines:read" POST "/projects/{id}/ci/lint" "Check a CI configuration without running it." => &[PROJECT, body(Kind::Text, "content", "YAML to check (default: the file in the repository)"), body(Kind::Text, "ref", "Branch")];
    "run_pipeline" "pipelines:write" POST "/projects/{id}/pipeline" "Run a new pipeline." => &[PROJECT, need(At::Body, Kind::Text, "ref", "Branch or tag"), body(Kind::Variables, "variables", "Pipeline variables")];
    "retry_pipeline" "pipelines:write" POST "/projects/{id}/pipelines/{pipeline_id}/retry" "Retry the failed jobs of a pipeline." => &[PROJECT, PIPELINE];
    "cancel_pipeline" "pipelines:write" POST "/projects/{id}/pipelines/{pipeline_id}/cancel" "Cancel a pipeline." => &[PROJECT, PIPELINE];
    "retry_job" "pipelines:write" POST "/projects/{id}/jobs/{job_id}/retry" "Retry a job." => &[PROJECT, JOB];
    "play_job" "pipelines:write" POST "/projects/{id}/jobs/{job_id}/play" "Start a manual job, such as a deployment." => &[PROJECT, JOB];
    "cancel_job" "pipelines:write" POST "/projects/{id}/jobs/{job_id}/cancel" "Cancel a job." => &[PROJECT, JOB];

    "list_project_variables" "variables:read" GET "/projects/{id}/variables" "List the CI/CD variables of a project: keys and settings. Values are never returned. Needs the Maintainer role." => &[PROJECT, AFTER];
    "list_inherited_variables" "variables:read" GET "/projects/{id}/inherited_variables" "List the CI/CD variables a project gets from its groups: keys, settings and the group. A variable of the project with the same key wins." => &[PROJECT, AFTER];
    "list_group_variables" "variables:read" GET "/groups/{id}/variables" "List the CI/CD variables of a group: keys and settings. Values are never returned. Group variables apply to every project of the group and its subgroups. Needs the Maintainer role." => &[GROUP, AFTER];
    "create_project_variable" "variables:write" POST "/projects/{id}/variables" "Create a CI/CD variable for the jobs of the project. Set `masked` for secrets, and `protected` if only protected branches need it." => &[PROJECT, need(At::Body, Kind::Text, "key", "Letters, digits and `_`"), need(At::Body, Kind::Text, "value", "Value, at most 10000 bytes"), body(Kind::Text, "variable_type", "`env_var` (default for a new variable) or `file`: jobs get the path of a file with the value"), body(Kind::Flag, "protected", "Only for jobs on protected branches and tags"), body(Kind::Flag, "masked", "Hide the value in job logs. It needs at least 8 characters and no spaces or line breaks; characters other than letters, digits and `_+=/@:.~-` also need `raw`"), body(Kind::Flag, "raw", "Do not expand `$` references in the value"), body(Kind::Text, "environment_scope", "Environments that get it, such as `production` or `review/*` (default: `*`, all)"), body(Kind::Text, "description", "What it is for")];
    "update_project_variable" "variables:write" PUT "/projects/{id}/variables/{key}" "Change the value or settings of a CI/CD variable of a project. Only the given fields change. The old value cannot be read or restored." => &[PROJECT, KEY, SCOPE, body(Kind::Text, "value", "New value, at most 10000 bytes"), body(Kind::Text, "variable_type", "`env_var` (default for a new variable) or `file`: jobs get the path of a file with the value"), body(Kind::Flag, "protected", "Only for jobs on protected branches and tags"), body(Kind::Flag, "masked", "Hide the value in job logs. It needs at least 8 characters and no spaces or line breaks; characters other than letters, digits and `_+=/@:.~-` also need `raw`"), body(Kind::Flag, "raw", "Do not expand `$` references in the value"), NEW_SCOPE, body(Kind::Text, "description", "What it is for")];
    "delete_project_variable" "variables:write" DELETE "/projects/{id}/variables/{key}" "Delete a CI/CD variable of a project. Its value cannot be restored." => &[PROJECT, KEY, SCOPE];
    "create_group_variable" "variables:write" POST "/groups/{id}/variables" "Create a CI/CD variable for every project of the group and its subgroups. Set `masked` for secrets, and `protected` if only protected branches need it." => &[GROUP, need(At::Body, Kind::Text, "key", "Letters, digits and `_`"), need(At::Body, Kind::Text, "value", "Value, at most 10000 bytes"), body(Kind::Text, "variable_type", "`env_var` (default for a new variable) or `file`: jobs get the path of a file with the value"), body(Kind::Flag, "protected", "Only for jobs on protected branches and tags"), body(Kind::Flag, "masked", "Hide the value in job logs. It needs at least 8 characters and no spaces or line breaks; characters other than letters, digits and `_+=/@:.~-` also need `raw`"), body(Kind::Flag, "raw", "Do not expand `$` references in the value"), body(Kind::Text, "environment_scope", "Environments that get it, such as `production` or `review/*` (default: `*`, all)"), body(Kind::Text, "description", "What it is for")];
    "update_group_variable" "variables:write" PUT "/groups/{id}/variables/{key}" "Change the value or settings of a CI/CD variable of a group. Only the given fields change. The old value cannot be read or restored." => &[GROUP, KEY, SCOPE, body(Kind::Text, "value", "New value, at most 10000 bytes"), body(Kind::Text, "variable_type", "`env_var` (default for a new variable) or `file`: jobs get the path of a file with the value"), body(Kind::Flag, "protected", "Only for jobs on protected branches and tags"), body(Kind::Flag, "masked", "Hide the value in job logs. It needs at least 8 characters and no spaces or line breaks; characters other than letters, digits and `_+=/@:.~-` also need `raw`"), body(Kind::Flag, "raw", "Do not expand `$` references in the value"), NEW_SCOPE, body(Kind::Text, "description", "What it is for")];
    "delete_group_variable" "variables:write" DELETE "/groups/{id}/variables/{key}" "Delete a CI/CD variable of a group. Its value cannot be restored." => &[GROUP, KEY, SCOPE];

    "list_wiki_pages" "wiki:read" GET "/projects/{id}/wikis" "List the wiki pages of a project." => &[PROJECT];
    "get_wiki_page" "wiki:read" GET "/projects/{id}/wikis/{slug}" "Read a wiki page." => &[PROJECT, path(Kind::Text, "slug", "Page slug")];
    "create_wiki_page" "wiki:write" POST "/projects/{id}/wikis" "Create a wiki page." => &[PROJECT, need(At::Body, Kind::Text, "title", "Title, with `/` for directories"), need(At::Body, Kind::Text, "content", "Markdown"), body(Kind::Text, "message", "Commit message")];
    "update_wiki_page" "wiki:write" PUT "/projects/{id}/wikis/{slug}" "Edit a wiki page." => &[PROJECT, path(Kind::Text, "slug", "Page slug"), body(Kind::Text, "title", "New title"), body(Kind::Text, "content", "Markdown"), body(Kind::Text, "message", "Commit message"), body(Kind::Text, "last_commit_sha", "Refuse if the page changed since this commit")];
}

/// A selection in catalogue order without duplicates; `None` when a key is unknown.
pub(super) fn selection(keys: &[String]) -> Option<Vec<String>> {
    if keys.iter().any(|k| PERMISSIONS.iter().all(|p| p.key != k)) {
        return None;
    }
    Some(
        PERMISSIONS
            .iter()
            .filter(|p| keys.iter().any(|k| k == p.key))
            .map(|p| p.key.to_owned())
            .collect(),
    )
}

pub(super) fn find(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.name == name)
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl Kind {
    fn schema(self) -> Value {
        match self {
            Self::Text => json!({"type": "string"}),
            Self::Integer => json!({"type": "integer"}),
            Self::Flag => json!({"type": "boolean"}),
            Self::Texts => json!({"type": "array", "items": {"type": "string"}}),
            Self::Integers => json!({"type": "array", "items": {"type": "integer"}}),
            Self::Actions => json!({"type": "array", "minItems": 1, "maxItems": 100, "items": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["create", "update", "delete", "move", "chmod"]},
                    "file_path": {"type": "string"},
                    "previous_path": {"type": "string", "description": "For `move`"},
                    "content": {"type": "string", "description": "The whole new content of the file"},
                    "encoding": {"type": "string", "enum": ["text", "base64"]},
                    "execute_filemode": {"type": "boolean"}
                },
                "required": ["action", "file_path"]
            }}),
            Self::Variables => json!({"type": "array", "items": {
                "type": "object",
                "properties": {"key": {"type": "string"}, "value": {"type": "string"}},
                "required": ["key", "value"]
            }}),
        }
    }
    fn accepts(self, value: &Value) -> bool {
        let all = |check: fn(&Value) -> bool| value.as_array().is_some_and(|v| v.iter().all(check));
        match self {
            Self::Text => value.is_string(),
            Self::Integer => value.is_i64(),
            Self::Flag => value.is_boolean(),
            Self::Texts => all(Value::is_string),
            Self::Integers => all(Value::is_i64),
            Self::Actions | Self::Variables => all(Value::is_object),
        }
    }
}

/// One API request.
#[derive(Debug)]
pub(super) struct Call {
    pub uri: String,
    pub body: Option<Value>,
}

impl Tool {
    pub(super) fn writes(&self) -> bool {
        PERMISSIONS
            .iter()
            .any(|p| p.key == self.permission && p.write)
    }

    /// The tool as `tools/list` describes it.
    pub(super) fn describe(&self) -> Value {
        let mut properties = Map::new();
        for a in self.args {
            let mut schema = a.kind.schema();
            schema["description"] = a.about.into();
            properties.insert(a.name.into(), schema);
        }
        let required: Vec<&str> = self
            .args
            .iter()
            .filter(|a| a.required)
            .map(|a| a.name)
            .collect();
        json!({
            "name": self.name,
            "description": self.about,
            "inputSchema": {"type": "object", "properties": properties, "required": required,
                "additionalProperties": false},
            "annotations": {"readOnlyHint": !self.writes(),
                "destructiveHint": matches!(self.name, "delete_branch" | "merge_merge_request" | "commit_files"
                    | "update_project_variable" | "delete_project_variable"
                    | "update_group_variable" | "delete_group_variable"),
                "openWorldHint": false},
        })
    }

    /// Checks the arguments and builds the request. Path values are fully encoded, so they
    /// cannot leave their segment.
    pub(super) fn call(&self, input: &Map<String, Value>) -> Result<Call, String> {
        if let Some(name) = input
            .keys()
            .find(|k| self.args.iter().all(|a| a.name != **k))
        {
            return Err(format!("unknown argument `{name}`"));
        }
        let mut uri = format!("/api/v1{}", self.template);
        let mut query: Vec<String> = self
            .fixed
            .iter()
            .map(|(k, v)| format!("{k}={}", encode(v)))
            .collect();
        let mut body = Map::new();
        for a in self.args {
            // Models often send null for an argument they leave out.
            let Some(value) = input.get(a.name).filter(|v| !v.is_null()) else {
                if a.required {
                    return Err(format!("missing argument `{}`", a.name));
                }
                continue;
            };
            // Numeric IDs are common for `project` and `group`.
            let number = (matches!(a.name, "project" | "group") && value.is_i64())
                .then(|| json!(value.to_string()));
            let value = number.as_ref().unwrap_or(value);
            if !a.kind.accepts(value) {
                return Err(format!("argument `{}` has the wrong type", a.name));
            }
            let text = || {
                value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned)
            };
            match a.at {
                At::Path => {
                    let text = text();
                    if text.is_empty() || matches!(text.as_str(), "." | "..") {
                        return Err(format!("argument `{}` is not valid", a.name));
                    }
                    uri = uri.replace(&format!("{{{}}}", a.api), &encode(&text));
                }
                At::Query => query.push(format!("{}={}", a.api, encode(&text()))),
                At::Body => {
                    body.insert(a.api.into(), value.clone());
                }
            }
        }
        if !query.is_empty() {
            uri.push('?');
            uri.push_str(&query.join("&"));
        }
        let has_body = self.args.iter().any(|a| a.at == At::Body);
        Ok(Call {
            uri,
            body: has_body.then_some(Value::Object(body)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use utoipa::OpenApi;

    fn input(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    /// Every tool is an operation of the documented API, with its parameters.
    #[test]
    fn tools_match_the_api() {
        let mut api = bigit_server::contract::IdentityApi::openapi();
        api.merge(bigit_server::repository::RepositoryApi::openapi());
        api.merge(bigit_server::planning::PlanningApi::openapi());
        api.merge(bigit_server::code_review::MergeRequestApi::openapi());
        api.merge(bigit_server::pipelines::CiApi::openapi());
        api.merge(bigit_server::integrations::IntegrationsApi::openapi());
        api.merge(bigit_server::content_api::ContentApi::openapi());
        api.merge(bigit_server::wiki_api::WikiApi::openapi());
        let api = serde_json::to_value(api).unwrap();
        let mut names = std::collections::BTreeSet::new();
        for tool in TOOLS {
            assert!(names.insert(tool.name), "{} twice", tool.name);
            // Every direct tool must pass through the MCP target check. Review new global tools.
            let target = match tool.template {
                "/projects" | "/groups" | "/search" | "/users" => None,
                path if path.starts_with("/projects/{id}") => Some("project"),
                path if path.starts_with("/groups/{id}") => Some("group"),
                _ => panic!("unclassified MCP operation: {}", tool.name),
            };
            if let Some(field) = target {
                assert!(
                    tool.args.iter().any(|a| a.at == At::Path
                        && a.required
                        && a.api == "id"
                        && a.name == field)
                );
            }
            assert!(PERMISSIONS.iter().any(|p| p.key == tool.permission));
            let path = format!("/api/v1{}", tool.template);
            let method = tool.method.as_str().to_ascii_lowercase();
            let operation = &api["paths"][&path][&method];
            assert!(operation.is_object(), "{} {path}", tool.name);
            let reference =
                operation["requestBody"]["content"]["application/json"]["schema"]["$ref"]
                    .as_str()
                    .and_then(|r| r.rsplit('/').next())
                    .unwrap_or_default();
            let schema = &api["components"]["schemas"][reference];
            for a in tool.args {
                let found = if a.at == At::Body {
                    schema["properties"][a.api].is_object()
                } else {
                    operation["parameters"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|p| p["name"] == a.api)
                };
                assert!(found, "{}: {}", tool.name, a.name);
            }
            for name in schema["required"].as_array().into_iter().flatten() {
                assert!(
                    tool.args.iter().any(|a| name == a.api && a.required),
                    "{}: {name} is required",
                    tool.name
                );
            }
            // Only reading tools sit behind reading permissions.
            assert!(
                tool.writes() || tool.method == Method::GET || tool.name == "check_ci_config",
                "{}",
                tool.name
            );
        }
        for p in PERMISSIONS {
            assert!(TOOLS.iter().any(|t| t.permission == p.key), "{}", p.key);
            assert_eq!(p.write, !p.key.ends_with(":read"));
        }
    }

    #[test]
    fn arguments_are_checked_and_encoded() {
        let file = find("get_file").unwrap();
        let call = file
            .call(&input(
                json!({"project":"a/b","path":"../x y?#","ref":"f&g=1"}),
            ))
            .unwrap();
        assert_eq!(
            call.uri,
            "/api/v1/projects/a%2Fb/repository/files/..%2Fx%20y%3F%23?ref=f%26g%3D1"
        );
        assert!(call.body.is_none());
        for bad in [
            json!({"path":"x"}),
            json!({"project":"..","path":"x"}),
            json!({"project":"","path":"x"}),
            json!({"project":"a","path":7}),
            json!({"project":"a","path":"x","extra":1}),
        ] {
            assert!(file.call(&input(bad)).is_err());
        }
        let issue = find("create_issue").unwrap();
        let call = issue
            .call(&input(
                json!({"project":7,"title":"T","labels":["a"],"due_date":null}),
            ))
            .unwrap();
        assert_eq!(call.uri, "/api/v1/projects/7/issues");
        assert_eq!(call.body, Some(json!({"title":"T","labels":["a"]})));
        let code = find("search_code").unwrap();
        assert_eq!(
            code.call(&input(json!({"search":"x"}))).unwrap().uri,
            "/api/v1/search?scope=blobs&search=x"
        );
    }

    /// The scope that selects a variable and the one it gets are separate arguments.
    #[test]
    fn variable_scopes_are_not_confused() {
        let call = find("update_group_variable")
            .unwrap()
            .call(&input(
                json!({"group":7,"key":"URL","environment_scope":"review/*",
                "new_environment_scope":"production"}),
            ))
            .unwrap();
        assert_eq!(
            call.uri,
            "/api/v1/groups/7/variables/URL?environment_scope=review%2F%2A"
        );
        assert_eq!(call.body, Some(json!({"environment_scope":"production"})));
        assert_eq!(
            find("list_project_variables")
                .unwrap()
                .call(&input(json!({"project":"a/b","cursor":9})))
                .unwrap()
                .uri,
            "/api/v1/projects/a%2Fb/variables?after=9"
        );
    }

    #[test]
    fn selections_are_checked() {
        let keys = |list: &[&str]| list.iter().map(|k| (*k).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            selection(&keys(&["issues:write", "projects:read", "issues:write"])),
            Some(keys(&["projects:read", "issues:write"]))
        );
        assert_eq!(selection(&keys(&["admin"])), None);
    }
}

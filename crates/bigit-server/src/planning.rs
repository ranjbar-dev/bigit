//! HTTP contract for issues, labels, milestones, discussions and notes, reactions and
//! to-dos (M3 planning). Field names follow GitLab's REST API where it has an equivalent.
use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, patch, post, put},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UserRef {
    pub id: i64,
    pub username: String,
    pub name: String,
    pub avatar_path: Option<String>,
    /// A bot account (`bigit-bot`, project/deploy token and deploy key users). Always
    /// present in responses.
    #[serde(default)]
    pub is_bot: bool,
}

/// A project label (`project_id`) or a group label (`group_id`). Names containing `::` are
/// scoped: an issue carries at most one label per scope.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Label {
    pub id: i64,
    pub name: String,
    /// `#rrggbb`
    pub color: String,
    /// Readable text color for `color`.
    pub text_color: String,
    pub description: String,
    pub project_id: Option<i64>,
    pub group_id: Option<i64>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MilestoneRef {
    pub id: i64,
    pub iid: i64,
    pub title: String,
    pub state: String,
    pub due_date: Option<String>,
    pub project_id: Option<i64>,
    pub group_id: Option<i64>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct IssueReferences {
    /// `#iid`
    pub short: String,
    /// `group/project#iid`
    pub full: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Issue {
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
    pub title: String,
    pub description: String,
    /// Sanitized HTML rendering of `description`.
    pub description_html: String,
    /// `opened` or `closed`
    pub state: String,
    pub confidential: bool,
    pub author: UserRef,
    pub assignees: Vec<UserRef>,
    pub labels: Vec<Label>,
    pub milestone: Option<MilestoneRef>,
    /// `YYYY-MM-DD`
    pub due_date: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
    pub closed_by: Option<UserRef>,
    pub user_notes_count: i64,
    pub upvotes: i64,
    pub downvotes: i64,
    /// Reactions grouped by emoji, in the order first used.
    pub award_emoji: Vec<AwardEmoji>,
    pub references: IssueReferences,
}

/// Reactions with one emoji on an issue, merge request or note.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AwardEmoji {
    pub name: String,
    pub count: i64,
    /// The viewer reacted with this emoji.
    pub user_reacted: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateIssue {
    pub title: String,
    pub description: Option<String>,
    pub confidential: Option<bool>,
    /// Label names (project or ancestor group labels). Reporter+.
    pub labels: Option<Vec<String>>,
    /// Reporter+.
    pub assignee_ids: Option<Vec<i64>>,
    /// Reporter+.
    pub milestone_id: Option<i64>,
    /// `YYYY-MM-DD`. Reporter+.
    pub due_date: Option<String>,
}

#[derive(Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateIssue {
    pub title: Option<String>,
    pub description: Option<String>,
    pub confidential: Option<bool>,
    /// `close` or `reopen`
    pub state_event: Option<String>,
    /// Replaces every label. Reporter+ (as are the label, assignee, milestone and due date fields).
    pub labels: Option<Vec<String>>,
    pub add_labels: Option<Vec<String>>,
    pub remove_labels: Option<Vec<String>>,
    /// `[]` removes every assignee.
    pub assignee_ids: Option<Vec<i64>>,
    /// `0` removes the milestone.
    pub milestone_id: Option<i64>,
    /// `""` removes the due date.
    pub due_date: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BulkUpdateIssues {
    /// At most 100 issue iids of the project.
    pub iids: Vec<i64>,
    pub state_event: Option<String>,
    pub confidential: Option<bool>,
    pub add_labels: Option<Vec<String>>,
    pub remove_labels: Option<Vec<String>>,
    pub assignee_ids: Option<Vec<i64>>,
    pub milestone_id: Option<i64>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BulkUpdated {
    /// The iids that exist in the project and were processed.
    pub iids: Vec<i64>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct IssueStatistics {
    pub all: i64,
    pub opened: i64,
    pub closed: i64,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub id: i64,
    pub discussion_id: i64,
    pub body: String,
    /// Sanitized HTML rendering of `body`.
    pub body_html: String,
    pub author: UserRef,
    /// System notes record activity (label, milestone, assignee, title, description,
    /// closed, reopened, confidential, due_date, cross_reference).
    pub system: bool,
    pub system_action: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub edited_at: Option<String>,
    /// Merge request diff notes only: the line the thread is on, traced to the latest
    /// version (the original position while the thread is outdated).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<DiffPosition>,
    /// Merge request notes only: when the note's suggestions were applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion_applied_at: Option<String>,
    /// Reactions grouped by emoji (system notes have none).
    pub award_emoji: Vec<AwardEmoji>,
}

/// A line in a merge request diff version (GitLab's text position). `old_line` alone is
/// a removed line, `new_line` alone an added line, both an unchanged line.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DiffPosition {
    /// The version's merge base.
    pub base_sha: String,
    /// The target branch head the version was compared against.
    pub start_sha: String,
    /// The version's source head.
    pub head_sha: String,
    pub old_path: String,
    pub new_path: String,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    /// `text` (the only supported kind).
    #[serde(default)]
    pub position_type: Option<String>,
    /// `<sha1(path)>_<old>_<new>` of the line (ignored on input).
    #[serde(default)]
    pub line_code: Option<String>,
    /// A multi-line comment (MR-3): the lines from `start` to `end` of this file's diff.
    /// `end` must be the line the position names (`old_line`/`new_line`), and `start`
    /// must not come after it. Omitted for a single-line comment.
    #[serde(default)]
    pub line_range: Option<LineRange>,
}

/// The lines a multi-line diff comment covers (GitLab's `line_range`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LineRange {
    pub start: LineRangePoint,
    pub end: LineRangePoint,
}

/// One end of a line range.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LineRangePoint {
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    /// `<sha1(path)>_<old>_<new>` of the line (ignored on input).
    #[serde(default)]
    pub line_code: Option<String>,
    /// `old` (a removed line), `new` (an added line) or `null` (unchanged); ignored on
    /// input.
    #[serde(default, rename = "type")]
    pub line_type: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Discussion {
    pub id: i64,
    /// A plain comment or system note rather than a thread.
    pub individual_note: bool,
    /// Merge request diff threads only: a push removed the line from the diff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outdated: Option<bool>,
    pub resolvable: bool,
    pub resolved: bool,
    pub resolved_by: Option<UserRef>,
    pub resolved_at: Option<String>,
    pub notes: Vec<Note>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NoteBody {
    pub body: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolveDiscussion {
    pub resolved: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Reaction {
    pub id: i64,
    /// Emoji short name such as `thumbsup`.
    pub name: String,
    pub user: UserRef,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateReaction {
    pub name: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateLabel {
    pub name: String,
    /// `#rgb` or `#rrggbb`
    pub color: String,
    pub description: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateLabel {
    pub name: Option<String>,
    pub color: Option<String>,
    pub description: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Milestone {
    pub id: i64,
    pub iid: i64,
    pub project_id: Option<i64>,
    pub group_id: Option<i64>,
    pub title: String,
    pub description: String,
    pub description_html: String,
    /// `active` or `closed`
    pub state: String,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
    /// The due date has passed.
    pub expired: bool,
    pub created_at: String,
    pub updated_at: String,
    /// Progress, counting only issues the requester can see.
    pub open_issues_count: i64,
    pub closed_issues_count: i64,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateMilestone {
    pub title: String,
    pub description: Option<String>,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateMilestone {
    pub title: Option<String>,
    pub description: Option<String>,
    /// `""` clears the date.
    pub start_date: Option<String>,
    /// `""` clears the date.
    pub due_date: Option<String>,
    /// `close` or `activate`
    pub state_event: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TodoProject {
    pub id: i64,
    pub full_path: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TodoTarget {
    pub id: i64,
    pub iid: i64,
    pub title: String,
    pub state: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Todo {
    pub id: i64,
    /// `assigned`, `mentioned`, `directly_addressed`, …, or `personal` for a to-do the
    /// user wrote themselves.
    pub action_name: String,
    /// `pending` or `done`
    pub state: String,
    pub created_at: String,
    /// Always present in responses.
    #[serde(default)]
    pub updated_at: String,
    pub author: UserRef,
    /// The target's project; for a personal to-do its linked project, when the caller
    /// can read it (else null).
    pub project: Option<TodoProject>,
    /// `issue`, `mr` or `personal`
    pub target_type: String,
    /// Null for a personal to-do.
    pub target: Option<TodoTarget>,
    pub note_id: Option<i64>,
    /// A personal to-do's title (null otherwise).
    #[serde(default)]
    pub title: Option<String>,
    /// A personal to-do's notes, plain text (null otherwise).
    #[serde(default)]
    pub description: Option<String>,
    /// A personal to-do's due date, `YYYY-MM-DD`.
    #[serde(default)]
    pub due_date: Option<String>,
    /// Hidden from the pending list until then (GitLab's snooze).
    #[serde(default)]
    pub snoozed_until: Option<String>,
}

/// `POST /todos`: a personal to-do for the caller.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateTodo {
    /// 1–255 characters.
    pub title: String,
    /// Plain text, at most 10 000 bytes.
    pub description: Option<String>,
    /// `YYYY-MM-DD`
    pub due_date: Option<String>,
    /// A project the caller can read.
    pub project_id: Option<i64>,
}

/// `PATCH /todos/{id}` (personal to-dos only). Omitted fields stay as they are.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateTodo {
    pub title: Option<String>,
    /// `""` clears the notes.
    pub description: Option<String>,
    /// `YYYY-MM-DD`; `""` clears the date.
    pub due_date: Option<String>,
    /// A project the caller can read; `0` removes the link.
    pub project_id: Option<i64>,
}

/// `POST /todos/bulk`: one action on up to 100 of the caller's to-dos.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BulkTodos {
    pub ids: Vec<i64>,
    /// `done`, `restore`, `snooze` or `unsnooze`
    pub action: String,
    /// For `snooze`: RFC 3339, in the future and at most a year ahead.
    pub snoozed_until: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BulkTodosResult {
    /// How many of the caller's to-dos changed (others' ids are ignored).
    pub updated: i64,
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

endpoint!(issues,get,"/api/v1/projects/{id}/issues",params(("id"=String,Path),("state"=Option<String>,Query,description="opened, closed or all"),("labels"=Option<String>,Query,description="Comma-separated label names (all must match), None or Any"),("milestone"=Option<String>,Query,description="Milestone title, None or Any"),("assignee_id"=Option<String>,Query,description="User ID, None or Any"),("assignee_username"=Option<String>,Query),("author_id"=Option<i64>,Query),("author_username"=Option<String>,Query),("search"=Option<String>,Query,description="Matches title and description"),("confidential"=Option<bool>,Query),("order_by"=Option<String>,Query,description="created_at (default) or updated_at"),("sort"=Option<String>,Query,description="desc (default) or asc"),("cursor"=Option<String>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[Issue]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(group_issues,get,"/api/v1/groups/{id}/issues",params(("id"=String,Path),("state"=Option<String>,Query,description="opened, closed or all"),("labels"=Option<String>,Query,description="Comma-separated label names (all must match), None or Any"),("milestone"=Option<String>,Query,description="Milestone title, None or Any"),("assignee_id"=Option<String>,Query,description="User ID, None or Any"),("assignee_username"=Option<String>,Query),("author_id"=Option<i64>,Query),("author_username"=Option<String>,Query),("search"=Option<String>,Query,description="Matches title and description"),("confidential"=Option<bool>,Query),("order_by"=Option<String>,Query,description="created_at (default) or updated_at"),("sort"=Option<String>,Query,description="desc (default) or asc"),("cursor"=Option<String>,Query,description="X-Next-Cursor of the previous page"),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[Issue],description="Issues of the projects in the group and its subgroups that the caller can read"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(group_issue_statistics,get,"/api/v1/groups/{id}/issues_statistics",params(("id"=String,Path),("labels"=Option<String>,Query),("milestone"=Option<String>,Query),("assignee_id"=Option<String>,Query),("assignee_username"=Option<String>,Query),("author_id"=Option<i64>,Query),("author_username"=Option<String>,Query),("search"=Option<String>,Query),("confidential"=Option<bool>,Query)),responses((status=200,body=IssueStatistics,description="Counts over the issues the caller can read in the group and its subgroups"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(issue_statistics,get,"/api/v1/projects/{id}/issues_statistics",params(("id"=String,Path),("labels"=Option<String>,Query),("milestone"=Option<String>,Query),("assignee_id"=Option<String>,Query),("assignee_username"=Option<String>,Query),("author_id"=Option<i64>,Query),("author_username"=Option<String>,Query),("search"=Option<String>,Query),("confidential"=Option<bool>,Query)),responses((status=200,body=IssueStatistics),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    create_issue,
    post,
    "/api/v1/projects/{id}/issues",
    params(("id" = String, Path)),
    request_body = CreateIssue,
    responses(
        (status = 200, body = Issue),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    issue,
    get,
    "/api/v1/projects/{id}/issues/{iid}",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = Issue),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    update_issue,
    patch,
    "/api/v1/projects/{id}/issues/{iid}",
    params(("id" = String, Path), ("iid" = i64, Path)),
    request_body = UpdateIssue,
    responses(
        (status = 200, body = Issue),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    bulk_update_issues,
    put,
    "/api/v1/projects/{id}/issues/bulk",
    params(("id" = String, Path)),
    request_body = BulkUpdateIssues,
    responses(
        (status = 200, body = BulkUpdated),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);

endpoint!(issue_discussions,get,"/api/v1/projects/{id}/issues/{iid}/discussions",params(("id"=String,Path),("iid"=i64,Path),("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[Discussion]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    create_issue_discussion,
    post,
    "/api/v1/projects/{id}/issues/{iid}/discussions",
    params(("id" = String, Path), ("iid" = i64, Path)),
    request_body = NoteBody,
    responses(
        (status = 200, body = Discussion),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    create_issue_note,
    post,
    "/api/v1/projects/{id}/issues/{iid}/notes",
    params(("id" = String, Path), ("iid" = i64, Path)),
    request_body = NoteBody,
    responses(
        (status = 200, body = Note),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    reply_issue_discussion,
    post,
    "/api/v1/projects/{id}/issues/{iid}/discussions/{discussion_id}/notes",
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
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    update_issue_note,
    patch,
    "/api/v1/projects/{id}/issues/{iid}/notes/{note_id}",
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
        (status = 403, description = "Not the author or Maintainer"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    delete_issue_note,
    delete,
    "/api/v1/projects/{id}/issues/{iid}/notes/{note_id}",
    params(
        ("id" = String, Path),
        ("iid" = i64, Path),
        ("note_id" = i64, Path)
    ),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Not the author or Maintainer"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    resolve_issue_discussion,
    put,
    "/api/v1/projects/{id}/issues/{iid}/discussions/{discussion_id}/resolve",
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
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);

endpoint!(issue_reactions,get,"/api/v1/projects/{id}/issues/{iid}/reactions",params(("id"=String,Path),("iid"=i64,Path),("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[Reaction]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    add_issue_reaction,
    post,
    "/api/v1/projects/{id}/issues/{iid}/reactions",
    params(("id" = String, Path), ("iid" = i64, Path)),
    request_body = CreateReaction,
    responses(
        (status = 200, body = Reaction),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Already reacted or archived project"
        )
    )
);
endpoint!(
    remove_issue_reaction,
    delete,
    "/api/v1/projects/{id}/issues/{iid}/reactions",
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
endpoint!(note_reactions,get,"/api/v1/projects/{id}/issues/{iid}/notes/{note_id}/reactions",params(("id"=String,Path),("iid"=i64,Path),("note_id"=i64,Path),("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[Reaction]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    add_note_reaction,
    post,
    "/api/v1/projects/{id}/issues/{iid}/notes/{note_id}/reactions",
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
            description = "Already reacted or archived project"
        )
    )
);
endpoint!(
    remove_note_reaction,
    delete,
    "/api/v1/projects/{id}/issues/{iid}/notes/{note_id}/reactions",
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

endpoint!(project_labels,get,"/api/v1/projects/{id}/labels",params(("id"=String,Path),("search"=Option<String>,Query),("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[Label]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    create_project_label,
    post,
    "/api/v1/projects/{id}/labels",
    params(("id" = String, Path)),
    request_body = CreateLabel,
    responses(
        (status = 200, body = Label),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Name taken or archived project")
    )
);
endpoint!(
    update_project_label,
    patch,
    "/api/v1/projects/{id}/labels/{label_id}",
    params(("id" = String, Path), ("label_id" = i64, Path)),
    request_body = UpdateLabel,
    responses(
        (status = 200, body = Label),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Name taken or archived project")
    )
);
endpoint!(
    delete_project_label,
    delete,
    "/api/v1/projects/{id}/labels/{label_id}",
    params(("id" = String, Path), ("label_id" = i64, Path)),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(group_labels,get,"/api/v1/groups/{id}/labels",params(("id"=String,Path),("search"=Option<String>,Query),("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[Label]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    create_group_label,
    post,
    "/api/v1/groups/{id}/labels",
    params(("id" = String, Path)),
    request_body = CreateLabel,
    responses(
        (status = 200, body = Label),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Name taken")
    )
);
endpoint!(
    update_group_label,
    patch,
    "/api/v1/groups/{id}/labels/{label_id}",
    params(("id" = String, Path), ("label_id" = i64, Path)),
    request_body = UpdateLabel,
    responses(
        (status = 200, body = Label),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Name taken")
    )
);
endpoint!(
    delete_group_label,
    delete,
    "/api/v1/groups/{id}/labels/{label_id}",
    params(("id" = String, Path), ("label_id" = i64, Path)),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found")
    )
);

endpoint!(project_milestones,get,"/api/v1/projects/{id}/milestones",params(("id"=String,Path),("state"=Option<String>,Query,description="active or closed"),("search"=Option<String>,Query),("include_ancestors"=Option<bool>,Query,description="Also list milestones of ancestor groups"),("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[Milestone]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    project_milestone,
    get,
    "/api/v1/projects/{id}/milestones/{milestone_id}",
    params(("id" = String, Path), ("milestone_id" = i64, Path)),
    responses(
        (status = 200, body = Milestone),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    create_project_milestone,
    post,
    "/api/v1/projects/{id}/milestones",
    params(("id" = String, Path)),
    request_body = CreateMilestone,
    responses(
        (status = 200, body = Milestone),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Title taken or archived project"
        )
    )
);
endpoint!(
    update_project_milestone,
    patch,
    "/api/v1/projects/{id}/milestones/{milestone_id}",
    params(("id" = String, Path), ("milestone_id" = i64, Path)),
    request_body = UpdateMilestone,
    responses(
        (status = 200, body = Milestone),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Title taken or archived project"
        )
    )
);
endpoint!(
    delete_project_milestone,
    delete,
    "/api/v1/projects/{id}/milestones/{milestone_id}",
    params(("id" = String, Path), ("milestone_id" = i64, Path)),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(group_milestones,get,"/api/v1/groups/{id}/milestones",params(("id"=String,Path),("state"=Option<String>,Query),("search"=Option<String>,Query),("include_ancestors"=Option<bool>,Query),("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[Milestone]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    group_milestone,
    get,
    "/api/v1/groups/{id}/milestones/{milestone_id}",
    params(("id" = String, Path), ("milestone_id" = i64, Path)),
    responses(
        (status = 200, body = Milestone),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    create_group_milestone,
    post,
    "/api/v1/groups/{id}/milestones",
    params(("id" = String, Path)),
    request_body = CreateMilestone,
    responses(
        (status = 200, body = Milestone),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Title taken")
    )
);
endpoint!(
    update_group_milestone,
    patch,
    "/api/v1/groups/{id}/milestones/{milestone_id}",
    params(("id" = String, Path), ("milestone_id" = i64, Path)),
    request_body = UpdateMilestone,
    responses(
        (status = 200, body = Milestone),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Title taken")
    )
);
endpoint!(
    delete_group_milestone,
    delete,
    "/api/v1/groups/{id}/milestones/{milestone_id}",
    params(("id" = String, Path), ("milestone_id" = i64, Path)),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found")
    )
);

endpoint!(
    users_lookup,
    get,
    "/api/v1/users",
    params(
        (
            "search" = Option<String>,
            Query,
            description = "Prefix of the username or name (at most 64 characters, case-insensitive); empty or absent lists everyone"
        ),
        (
            "cursor" = Option<String>,
            Query,
            description = "X-Next-Cursor of the previous page (the last lowercased username)"
        ),
        ("per_page" = Option<i64>, Query, minimum = 1, maximum = 20),
        (
            "exclude_project_id" = Option<i64>,
            Query,
            description = "Leave out the direct members of this project (the caller must be able to read it)"
        ),
        (
            "exclude_group_id" = Option<i64>,
            Query,
            description = "Leave out the direct members of this group (the caller must be able to read it)"
        )
    ),
    responses(
        (
            status = 200,
            body = [UserRef],
            description = "Active, non-bot users for pickers (signed-in callers only), by username; X-Next-Cursor and Link rel=next when there are more"
        ),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Rejected access token"),
        (status = 404, description = "Not signed in, or the excluded project or group is hidden"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    project_users,
    get,
    "/api/v1/projects/{id}/users",
    params(
        ("id" = String, Path),
        (
            "search" = Option<String>,
            Query,
            description = "Case-insensitive substring of the username or name (1-255 characters)"
        ),
        (
            "cursor" = Option<String>,
            Query,
            description = "X-Next-Cursor of the previous page (the last lowercased username)"
        ),
        ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)
    ),
    responses(
        (
            status = 200,
            body = [ProjectMember],
            description = "Active human members of the project and its ancestor groups, by username"
        ),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    group_users,
    get,
    "/api/v1/groups/{id}/users",
    params(
        ("id" = String, Path),
        (
            "search" = Option<String>,
            Query,
            description = "Case-insensitive substring of the username or name (1-255 characters)"
        ),
        (
            "cursor" = Option<String>,
            Query,
            description = "X-Next-Cursor of the previous page (the last lowercased username)"
        ),
        ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)
    ),
    responses(
        (
            status = 200,
            body = [ProjectMember],
            description = "Active human members of the group and its ancestor groups, by username"
        ),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    todos,
    get,
    "/api/v1/todos",
    params(
        ("state" = Option<String>, Query, description = "pending (default; not snoozed), snoozed or done"),
        ("project_id" = Option<i64>, Query),
        ("author_id" = Option<i64>, Query),
        ("action" = Option<String>, Query, description = "assigned, mentioned, directly_addressed, review_requested, approval_required, build_failed, marked, unmergeable or personal"),
        ("type" = Option<String>, Query, description = "issue, mr or personal"),
        ("sort" = Option<String>, Query, description = "created_desc (default) or created_asc"),
        ("cursor" = Option<i64>, Query),
        ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)
    ),
    responses(
        (status = 200, body = [Todo]),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required")
    )
);
endpoint!(
    create_todo,
    post,
    "/api/v1/todos",
    request_body = CreateTodo,
    responses(
        (status = 201, body = Todo),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Linked project not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    update_todo,
    patch,
    "/api/v1/todos/{id}",
    params(("id" = i64, Path)),
    request_body = UpdateTodo,
    responses(
        (status = 200, body = Todo),
        (
            status = 400,
            description = "Invalid input, or not a personal to-do"
        ),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    delete_todo,
    delete,
    "/api/v1/todos/{id}",
    params(("id" = i64, Path)),
    responses(
        (status = 204, description = "Deleted"),
        (status = 400, description = "Not a personal to-do"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    bulk_todos,
    post,
    "/api/v1/todos/bulk",
    request_body = BulkTodos,
    responses(
        (status = 200, body = BulkTodosResult),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required")
    )
);
endpoint!(
    todo_done,
    post,
    "/api/v1/todos/{id}/done",
    params(("id" = i64, Path)),
    responses(
        (status = 204, description = "Marked as done"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    todo_restore,
    post,
    "/api/v1/todos/{id}/restore",
    params(("id" = i64, Path)),
    responses(
        (status = 204, description = "Moved back to the pending list"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    issue_todo,
    get,
    "/api/v1/projects/{id}/issues/{iid}/todo",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = TodoState),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    mark_issue_todo,
    post,
    "/api/v1/projects/{id}/issues/{iid}/todo",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = TodoState),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    resolve_issue_todo,
    delete,
    "/api/v1/projects/{id}/issues/{iid}/todo",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = TodoState),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    merge_request_todo,
    get,
    "/api/v1/projects/{id}/merge_requests/{iid}/todo",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = TodoState),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    mark_merge_request_todo,
    post,
    "/api/v1/projects/{id}/merge_requests/{iid}/todo",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = TodoState),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    resolve_merge_request_todo,
    delete,
    "/api/v1/projects/{id}/merge_requests/{iid}/todo",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = TodoState),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    todos_done,
    post,
    "/api/v1/todos/mark_all_done",
    responses(
        (status = 204, description = "Marked as done"),
        (status = 401, description = "Authentication required")
    )
);

/// Text to render as it would appear in this project.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewMarkdown {
    pub text: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderedMarkdown {
    /// Sanitized HTML; references resolve only to items the viewer can read.
    pub html: String,
}

/// Check or uncheck one task-list item of a description or note.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ToggleTask {
    /// Zero-based index of the task item in document order.
    pub index: usize,
    pub checked: bool,
    /// The full text the client toggled; 409 when the stored text differs.
    pub expected: String,
}

/// Whether the caller has a pending to-do for an issue or merge request.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TodoState {
    pub pending: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TodoCount {
    /// Pending to-dos the user can still read, at most 1000.
    pub pending: i64,
}

/// A user who can be assigned or mentioned in a project (or picked in a group).
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectMember {
    pub id: i64,
    pub username: String,
    pub name: String,
    pub avatar_path: Option<String>,
    /// The highest of the direct and inherited access levels.
    pub access_level: i16,
}

endpoint!(
    preview_markdown,
    post,
    "/api/v1/projects/{id}/preview_markdown",
    params(("id" = String, Path)),
    request_body = PreviewMarkdown,
    responses(
        (status = 200, body = RenderedMarkdown),
        (status = 400, description = "Text over 100 KiB or invalid"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Too many previews")
    )
);
endpoint!(
    todo_count,
    get,
    "/api/v1/todos/count",
    responses(
        (status = 200, body = TodoCount),
        (status = 401, description = "Authentication required")
    )
);
endpoint!(
    markdown_image,
    get,
    "/api/v1/markdown/image",
    params(("url" = String, Query, description = "Address of a remote image")),
    responses(
        (status = 200, body = Vec<u8>, content_type = "image/*"),
        (status = 400, description = "Not an http(s) address"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "No image there"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(project_members_all,get,"/api/v1/projects/{id}/members/all",params(("id"=String,Path),("search"=Option<String>,Query,description="Matches username or name"),("cursor"=Option<i64>,Query,description="User ID to continue after"),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[ProjectMember]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    toggle_issue_task,
    put,
    "/api/v1/projects/{id}/issues/{iid}/tasks",
    params(("id" = String, Path), ("iid" = i64, Path)),
    request_body = ToggleTask,
    responses(
        (status = 200, body = Issue),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Cannot edit this issue"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "The description changed, or archived project"
        ),
        (status = 422, description = "No task item at this index")
    )
);
endpoint!(
    toggle_issue_note_task,
    put,
    "/api/v1/projects/{id}/issues/{iid}/notes/{note_id}/tasks",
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

#[derive(OpenApi)]
#[openapi(
    paths(
        preview_markdown,
        markdown_image,
        todo_count,
        project_members_all,
        toggle_issue_task,
        toggle_issue_note_task,
        issues,
        issue_statistics,
        group_issues,
        group_issue_statistics,
        create_issue,
        issue,
        update_issue,
        bulk_update_issues,
        issue_discussions,
        create_issue_discussion,
        create_issue_note,
        reply_issue_discussion,
        update_issue_note,
        delete_issue_note,
        resolve_issue_discussion,
        issue_reactions,
        add_issue_reaction,
        remove_issue_reaction,
        note_reactions,
        add_note_reaction,
        remove_note_reaction,
        project_labels,
        create_project_label,
        update_project_label,
        delete_project_label,
        group_labels,
        create_group_label,
        update_group_label,
        delete_group_label,
        project_milestones,
        project_milestone,
        create_project_milestone,
        update_project_milestone,
        delete_project_milestone,
        group_milestones,
        group_milestone,
        create_group_milestone,
        update_group_milestone,
        delete_group_milestone,
        users_lookup,
        project_users,
        group_users,
        todos,
        create_todo,
        update_todo,
        delete_todo,
        bulk_todos,
        todo_done,
        todo_restore,
        issue_todo,
        mark_issue_todo,
        resolve_issue_todo,
        merge_request_todo,
        mark_merge_request_todo,
        resolve_merge_request_todo,
        todos_done
    ),
    components(schemas(
        UserRef,
        Label,
        MilestoneRef,
        IssueReferences,
        Issue,
        CreateIssue,
        UpdateIssue,
        BulkUpdateIssues,
        BulkUpdated,
        IssueStatistics,
        Note,
        DiffPosition,
        LineRange,
        LineRangePoint,
        Discussion,
        NoteBody,
        ResolveDiscussion,
        Reaction,
        CreateReaction,
        CreateLabel,
        UpdateLabel,
        Milestone,
        CreateMilestone,
        UpdateMilestone,
        TodoProject,
        TodoTarget,
        Todo,
        CreateTodo,
        UpdateTodo,
        BulkTodos,
        BulkTodosResult,
        AwardEmoji,
        PreviewMarkdown,
        RenderedMarkdown,
        ToggleTask,
        TodoCount,
        TodoState,
        ProjectMember
    ))
)]
pub struct PlanningApi;

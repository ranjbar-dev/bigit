//! HTTP contract for issue boards (ISS-5): project and group boards, their lists, the
//! issues of a list in board order, and moving and reordering issues. Field names follow
//! GitLab's REST API (`list_type`, `move_before_id`, `move_after_id`).
use crate::planning::{Label, MilestoneRef, UserRef};
use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, post, put},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

/// A list (column) of a board. `backlog` ("Open") shows open issues carrying none of the
/// board's list labels, `label` shows open issues with its label, `closed` every closed
/// issue. Lists are ordered backlog, label lists by `position`, closed.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BoardList {
    pub id: i64,
    pub board_id: i64,
    /// `backlog`, `label` or `closed`
    pub list_type: String,
    /// The list's label (label lists only).
    pub label: Option<Label>,
    /// 0-based order of label lists; `null` for backlog and closed.
    pub position: Option<i32>,
    /// Issues in this list that the caller can read.
    pub issues_count: i64,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Board {
    pub id: i64,
    pub name: String,
    /// Set for project boards.
    pub project_id: Option<i64>,
    /// Set for group boards.
    pub group_id: Option<i64>,
    pub hide_backlog_list: bool,
    pub hide_closed_list: bool,
    /// Every list, hidden backlog and closed lists included, in display order.
    pub lists: Vec<BoardList>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateBoard {
    pub name: String,
}

#[derive(Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateBoard {
    pub name: Option<String>,
    pub hide_backlog_list: Option<bool>,
    pub hide_closed_list: Option<bool>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateBoardList {
    /// A label of the project or of an ancestor group (project boards), or of the group or
    /// an ancestor (group boards). Appended after the last label list.
    pub label_id: i64,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateBoardList {
    /// New 0-based position among the label lists; the others shift.
    pub position: i32,
}

/// An issue card on a board.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BoardIssue {
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
    pub title: String,
    /// `opened` or `closed`
    pub state: String,
    pub confidential: bool,
    pub labels: Vec<Label>,
    pub assignees: Vec<UserRef>,
    pub milestone: Option<MilestoneRef>,
    /// `YYYY-MM-DD`
    pub due_date: Option<String>,
    pub user_notes_count: i64,
    /// `group/project#iid`
    pub reference: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Move an issue on a board (drag and drop). Moving between label lists swaps the two
/// list labels, moving to the closed list closes the issue (and removes the source list's
/// label), moving out of it reopens it. `move_before_id` and `move_after_id` are the
/// global IDs of the neighbouring cards in the target list (above and below).
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveIssue {
    pub board_id: i64,
    pub from_list_id: Option<i64>,
    pub to_list_id: Option<i64>,
    /// The issue that will be directly above the moved issue.
    pub move_before_id: Option<i64>,
    /// The issue that will be directly below the moved issue.
    pub move_after_id: Option<i64>,
}

/// GitLab's `PUT /issues/:iid/reorder`: place the issue between two others.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReorderIssue {
    pub move_before_id: Option<i64>,
    pub move_after_id: Option<i64>,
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

endpoint!(project_boards,get,"/api/v1/projects/{id}/boards",params(("id"=String,Path),("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[Board]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    create_project_board,
    post,
    "/api/v1/projects/{id}/boards",
    params(("id" = String, Path)),
    request_body = CreateBoard,
    responses(
        (status = 200, body = Board),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Reporter or higher required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    project_board,
    get,
    "/api/v1/projects/{id}/boards/{board_id}",
    params(("id" = String, Path), ("board_id" = i64, Path)),
    responses(
        (status = 200, body = Board),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    update_project_board,
    put,
    "/api/v1/projects/{id}/boards/{board_id}",
    params(("id" = String, Path), ("board_id" = i64, Path)),
    request_body = UpdateBoard,
    responses(
        (status = 200, body = Board),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Reporter or higher required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    delete_project_board,
    delete,
    "/api/v1/projects/{id}/boards/{board_id}",
    params(("id" = String, Path), ("board_id" = i64, Path)),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Reporter or higher required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(project_board_lists,get,"/api/v1/projects/{id}/boards/{board_id}/lists",params(("id"=String,Path),("board_id"=i64,Path),("labels"=Option<String>,Query,description="Comma-separated label names (all must match), None or Any"),("milestone"=Option<String>,Query,description="Milestone title, None or Any"),("assignee_id"=Option<String>,Query,description="User ID, None or Any"),("assignee_username"=Option<String>,Query),("author_id"=Option<i64>,Query),("author_username"=Option<String>,Query),("search"=Option<String>,Query,description="Matches title and description"),("confidential"=Option<bool>,Query)),responses((status=200,body=[BoardList],description="Every list with the count of matching issues the caller can read"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    create_project_board_list,
    post,
    "/api/v1/projects/{id}/boards/{board_id}/lists",
    params(("id" = String, Path), ("board_id" = i64, Path)),
    request_body = CreateBoardList,
    responses(
        (status = 200, body = BoardList),
        (status = 400, description = "Unknown label or invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Reporter or higher required"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "The label already has a list, or archived project"
        )
    )
);
endpoint!(
    update_project_board_list,
    put,
    "/api/v1/projects/{id}/boards/{board_id}/lists/{list_id}",
    params(
        ("id" = String, Path),
        ("board_id" = i64, Path),
        ("list_id" = i64, Path)
    ),
    request_body = UpdateBoardList,
    responses(
        (status = 200, body = BoardList),
        (
            status = 400,
            description = "Invalid input or not a label list"
        ),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Reporter or higher required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    delete_project_board_list,
    delete,
    "/api/v1/projects/{id}/boards/{board_id}/lists/{list_id}",
    params(
        ("id" = String, Path),
        ("board_id" = i64, Path),
        ("list_id" = i64, Path)
    ),
    responses(
        (status = 204, description = "Deleted"),
        (
            status = 400,
            description = "Backlog and closed lists are hidden, not deleted"
        ),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Reporter or higher required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(project_board_list_issues,get,"/api/v1/projects/{id}/boards/{board_id}/lists/{list_id}/issues",params(("id"=String,Path),("board_id"=i64,Path),("list_id"=i64,Path),("labels"=Option<String>,Query,description="Comma-separated label names (all must match), None or Any"),("milestone"=Option<String>,Query,description="Milestone title, None or Any"),("assignee_id"=Option<String>,Query,description="User ID, None or Any"),("assignee_username"=Option<String>,Query),("author_id"=Option<i64>,Query),("author_username"=Option<String>,Query),("search"=Option<String>,Query,description="Matches title and description"),("confidential"=Option<bool>,Query),("cursor"=Option<String>,Query,description="X-Next-Cursor of the previous page"),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[BoardIssue],description="Issues of the list in board order (relative position, then newest first)"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));

endpoint!(group_boards,get,"/api/v1/groups/{id}/boards",params(("id"=String,Path),("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[Board]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    create_group_board,
    post,
    "/api/v1/groups/{id}/boards",
    params(("id" = String, Path)),
    request_body = CreateBoard,
    responses(
        (status = 200, body = Board),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Reporter or higher required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    group_board,
    get,
    "/api/v1/groups/{id}/boards/{board_id}",
    params(("id" = String, Path), ("board_id" = i64, Path)),
    responses(
        (status = 200, body = Board),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    update_group_board,
    put,
    "/api/v1/groups/{id}/boards/{board_id}",
    params(("id" = String, Path), ("board_id" = i64, Path)),
    request_body = UpdateBoard,
    responses(
        (status = 200, body = Board),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Reporter or higher required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    delete_group_board,
    delete,
    "/api/v1/groups/{id}/boards/{board_id}",
    params(("id" = String, Path), ("board_id" = i64, Path)),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Reporter or higher required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(group_board_lists,get,"/api/v1/groups/{id}/boards/{board_id}/lists",params(("id"=String,Path),("board_id"=i64,Path),("labels"=Option<String>,Query,description="Comma-separated label names (all must match), None or Any"),("milestone"=Option<String>,Query,description="Milestone title, None or Any"),("assignee_id"=Option<String>,Query,description="User ID, None or Any"),("assignee_username"=Option<String>,Query),("author_id"=Option<i64>,Query),("author_username"=Option<String>,Query),("search"=Option<String>,Query,description="Matches title and description"),("confidential"=Option<bool>,Query)),responses((status=200,body=[BoardList],description="Every list with the count of matching issues the caller can read in the group and its subgroups"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));
endpoint!(
    create_group_board_list,
    post,
    "/api/v1/groups/{id}/boards/{board_id}/lists",
    params(("id" = String, Path), ("board_id" = i64, Path)),
    request_body = CreateBoardList,
    responses(
        (status = 200, body = BoardList),
        (status = 400, description = "Unknown label or invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Reporter or higher required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "The label already has a list")
    )
);
endpoint!(
    update_group_board_list,
    put,
    "/api/v1/groups/{id}/boards/{board_id}/lists/{list_id}",
    params(
        ("id" = String, Path),
        ("board_id" = i64, Path),
        ("list_id" = i64, Path)
    ),
    request_body = UpdateBoardList,
    responses(
        (status = 200, body = BoardList),
        (
            status = 400,
            description = "Invalid input or not a label list"
        ),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Reporter or higher required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    delete_group_board_list,
    delete,
    "/api/v1/groups/{id}/boards/{board_id}/lists/{list_id}",
    params(
        ("id" = String, Path),
        ("board_id" = i64, Path),
        ("list_id" = i64, Path)
    ),
    responses(
        (status = 204, description = "Deleted"),
        (
            status = 400,
            description = "Backlog and closed lists are hidden, not deleted"
        ),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Reporter or higher required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(group_board_list_issues,get,"/api/v1/groups/{id}/boards/{board_id}/lists/{list_id}/issues",params(("id"=String,Path),("board_id"=i64,Path),("list_id"=i64,Path),("labels"=Option<String>,Query,description="Comma-separated label names (all must match), None or Any"),("milestone"=Option<String>,Query,description="Milestone title, None or Any"),("assignee_id"=Option<String>,Query,description="User ID, None or Any"),("assignee_username"=Option<String>,Query),("author_id"=Option<i64>,Query),("author_username"=Option<String>,Query),("search"=Option<String>,Query,description="Matches title and description"),("confidential"=Option<bool>,Query),("cursor"=Option<String>,Query,description="X-Next-Cursor of the previous page"),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[BoardIssue],description="Issues of the list from every project of the group and its subgroups that the caller can read, in board order"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=404,description="Not found")));

endpoint!(
    move_issue,
    post,
    "/api/v1/projects/{id}/issues/{iid}/move",
    params(("id" = String, Path), ("iid" = i64, Path)),
    request_body = MoveIssue,
    responses(
        (status = 200, body = BoardIssue),
        (status = 400, description = "Invalid lists or neighbours"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Reporter or higher required"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description =
                "The neighbours are no longer adjacent in that order, or archived project"
        )
    )
);
endpoint!(
    reorder_issue,
    put,
    "/api/v1/projects/{id}/issues/{iid}/reorder",
    params(("id" = String, Path), ("iid" = i64, Path)),
    request_body = ReorderIssue,
    responses(
        (status = 200, body = BoardIssue),
        (status = 400, description = "Invalid neighbours"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Reporter or higher required"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "The neighbours are out of order, or archived project"
        )
    )
);

#[derive(OpenApi)]
#[openapi(
    paths(
        project_boards,
        create_project_board,
        project_board,
        update_project_board,
        delete_project_board,
        project_board_lists,
        create_project_board_list,
        update_project_board_list,
        delete_project_board_list,
        project_board_list_issues,
        group_boards,
        create_group_board,
        group_board,
        update_group_board,
        delete_group_board,
        group_board_lists,
        create_group_board_list,
        update_group_board_list,
        delete_group_board_list,
        group_board_list_issues,
        move_issue,
        reorder_issue
    ),
    components(schemas(
        Board,
        BoardList,
        CreateBoard,
        UpdateBoard,
        CreateBoardList,
        UpdateBoardList,
        BoardIssue,
        MoveIssue,
        ReorderIssue
    ))
)]
pub struct BoardApi;

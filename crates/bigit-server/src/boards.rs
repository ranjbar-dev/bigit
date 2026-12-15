//! Issue boards (ISS-5): project and group boards, label lists, board-ordered issue
//! lists, drag-and-drop moves and reordering.
//!
//! Access follows GitLab: anyone who can read the project's issues (or Guest+ in the
//! group) reads a board; Reporter+ creates, edits and deletes boards and lists and moves
//! issues. Hidden projects, groups and boards are 404. Issues in lists are filtered per
//! viewer exactly like the issue lists (confidential issues only for Reporter+, the author
//! and assignees), on group boards per project.
use crate::issues::{
    self, Paths, Users, internal, label_json, page_size, paged,
    service::{self, Patch},
    views::{self, Params},
};
use crate::namespaces::Authorized;
use axum::{
    Json,
    extract::{OriginalUri, Path, Query},
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use bigit_core::issues as rules;
use bigit_db::{
    PgPool,
    boards::{self as db, Parent, Placement},
    issues::Scope,
    namespaces as ns,
};
use bigit_server::board_api as api;
use serde::Deserialize;
use std::collections::HashMap;

#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, Status>;
const BAD: Status = Status::BAD_REQUEST;
const HIDDEN: Status = Status::NOT_FOUND;
const DENIED: Status = Status::FORBIDDEN;
const CONFLICT: Status = Status::CONFLICT;

pub fn register(mut app: axum::Router) -> axum::Router {
    app = api::project_boards(app, project_boards);
    app = api::create_project_board(app, create_project_board);
    app = api::project_board(app, project_board);
    app = api::update_project_board(app, update_project_board);
    app = api::delete_project_board(app, delete_project_board);
    app = api::project_board_lists(app, project_lists);
    app = api::create_project_board_list(app, create_project_list);
    app = api::update_project_board_list(app, update_project_list);
    app = api::delete_project_board_list(app, delete_project_list);
    app = api::project_board_list_issues(app, project_list_issues);
    app = api::group_boards(app, group_boards);
    app = api::create_group_board(app, create_group_board);
    app = api::group_board(app, group_board);
    app = api::update_group_board(app, update_group_board);
    app = api::delete_group_board(app, delete_group_board);
    app = api::group_board_lists(app, group_lists);
    app = api::create_group_board_list(app, create_group_list);
    app = api::update_group_board_list(app, update_group_list);
    app = api::delete_group_board_list(app, delete_group_list);
    app = api::group_board_list_issues(app, group_list_issues);
    app = api::move_issue(app, move_issue);
    api::reorder_issue(app, reorder)
}

/// The project or group addressed by a board route, with the viewer's role.
struct Owner {
    parent: Parent,
    scope: db::Scope,
    level: i16,
}

impl Owner {
    async fn project(a: &Authorized, id: &str, write: bool) -> Result<(Self, Scope)> {
        let s = issues::project(a, id, write, true).await?;
        Ok((
            Self {
                parent: Parent::Project(s.id),
                scope: db::Scope {
                    project_id: Some(s.id),
                    group_namespace_id: None,
                },
                level: s.level,
            },
            s,
        ))
    }
    async fn group(a: &Authorized, id: &str) -> Result<Self> {
        let g = issues::group(a, id).await?;
        Ok(Self {
            parent: Parent::Group(g.id),
            scope: db::Scope {
                project_id: None,
                group_namespace_id: Some(g.namespace_id),
            },
            level: g.level,
        })
    }
    /// Board and list configuration: Reporter+ (GitLab's `admin_issue_board`).
    fn configure(&self) -> Result<()> {
        if rules::can_admin_issues(self.level) {
            Ok(())
        } else {
            Err(DENIED)
        }
    }
    async fn board(&self, pool: &PgPool, id: i64) -> Result<db::Board> {
        db::board(pool, self.parent, id)
            .await
            .map_err(internal)?
            .ok_or(HIDDEN)
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct FilterParams {
    labels: Option<String>,
    milestone: Option<String>,
    assignee_id: Option<String>,
    assignee_username: Option<String>,
    author_id: Option<i64>,
    author_username: Option<String>,
    search: Option<String>,
    confidential: Option<bool>,
    cursor: Option<String>,
    per_page: Option<i64>,
}

impl FilterParams {
    /// `None`: a username matched nobody, so nothing matches.
    async fn build(&self, pool: &PgPool) -> Result<Option<views::Filters>> {
        let p = Params {
            labels: self.labels.clone(),
            milestone: self.milestone.clone(),
            assignee_id: self.assignee_id.clone(),
            assignee_username: self.assignee_username.clone(),
            author_id: self.author_id,
            author_username: self.author_username.clone(),
            search: self.search.clone(),
            confidential: self.confidential,
            ..Params::default()
        };
        views::build(pool, &p).await
    }
}

fn filter(f: &views::Filters, viewer: i64) -> db::Filter<'_> {
    db::Filter {
        viewer,
        confidential: f.confidential,
        author_id: f.author_id,
        assignee: f.assignee,
        assignee_id: f.assignee_id,
        labels: &f.labels,
        label_presence: f.label_presence,
        milestone: f.milestone,
        milestone_title: f.milestone_title.as_deref(),
        search: f.search.as_deref(),
    }
}

fn unfiltered(viewer: i64) -> db::Filter<'static> {
    db::Filter {
        viewer,
        confidential: None,
        author_id: None,
        assignee: bigit_db::issues::Presence::Ignore,
        assignee_id: None,
        labels: &[],
        label_presence: bigit_db::issues::Presence::Ignore,
        milestone: bigit_db::issues::Presence::Ignore,
        milestone_title: None,
        search: None,
    }
}

/// Lists (with labels and per-viewer counts) of `boards`, keyed by board, in a constant
/// number of queries.
async fn lists_of(
    pool: &PgPool,
    owner: &Owner,
    f: &db::Filter<'_>,
    boards: &[i64],
) -> Result<HashMap<i64, Vec<api::BoardList>>> {
    if boards.is_empty() {
        return Ok(HashMap::new());
    }
    let (rows, counts) = tokio::try_join!(
        db::lists(pool, boards),
        db::counts(pool, owner.scope, f, boards)
    )
    .map_err(internal)?;
    let label_ids: Vec<i64> = rows.iter().filter_map(|l| l.label_id).collect();
    let labels: HashMap<i64, db::LabelRow> = db::labels(pool, &label_ids)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|l| (l.id, l))
        .collect();
    let counts: HashMap<i64, i64> = counts.into_iter().map(|c| (c.id, c.count)).collect();
    let mut out: HashMap<i64, Vec<api::BoardList>> = HashMap::new();
    for l in rows {
        out.entry(l.board_id)
            .or_default()
            .push(list_json(&labels, &counts, l));
    }
    Ok(out)
}

fn list_json(
    labels: &HashMap<i64, db::LabelRow>,
    counts: &HashMap<i64, i64>,
    l: db::List,
) -> api::BoardList {
    api::BoardList {
        id: l.id,
        board_id: l.board_id,
        label: l.label_id.and_then(|id| labels.get(&id)).map(|r| {
            label_json(bigit_db::issues::LabelLink {
                target_id: 0,
                id: r.id,
                title: r.title.clone(),
                color: r.color.clone(),
                description: r.description.clone(),
                project_id: r.project_id,
                group_id: r.group_id,
            })
        }),
        list_type: l.kind,
        position: l.position,
        issues_count: counts.get(&l.id).copied().unwrap_or(0),
    }
}

async fn boards_json(
    pool: &PgPool,
    owner: &Owner,
    viewer: i64,
    boards: Vec<db::Board>,
) -> Result<Vec<api::Board>> {
    let ids: Vec<i64> = boards.iter().map(|b| b.id).collect();
    let mut lists = lists_of(pool, owner, &unfiltered(viewer), &ids).await?;
    Ok(boards
        .into_iter()
        .map(|b| api::Board {
            lists: lists.remove(&b.id).unwrap_or_default(),
            id: b.id,
            name: b.name,
            project_id: b.project_id,
            group_id: b.group_id,
            hide_backlog_list: b.hide_backlog_list,
            hide_closed_list: b.hide_closed_list,
        })
        .collect())
}

async fn board_json(pool: &PgPool, owner: &Owner, viewer: i64, id: i64) -> Result<api::Board> {
    let board = owner.board(pool, id).await?;
    boards_json(pool, owner, viewer, vec![board])
        .await?
        .pop()
        .ok_or(Status::INTERNAL_SERVER_ERROR)
}

/// Board cards for a page, with a constant number of queries.
async fn cards(pool: &PgPool, rows: Vec<db::BoardIssue>) -> Result<Vec<api::BoardIssue>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<i64> = rows.iter().map(|i| i.id).collect();
    let milestone_ids: Vec<i64> = rows.iter().filter_map(|i| i.milestone_id).collect();
    let projects: Vec<i64> = rows.iter().map(|i| i.project_id).collect();
    let (assignees, labels, notes, milestones) = tokio::try_join!(
        bigit_db::issues::assignees(pool, &ids),
        bigit_db::issues::labels(pool, "issue", &ids),
        bigit_db::issues::note_counts(pool, "issue", &ids),
        issues::milestones::refs(pool, &milestone_ids),
    )
    .map_err(internal)?;
    let paths = Paths::load(pool, projects).await?;
    let users = Users::load(pool, assignees.iter().map(|a| a.user_id).collect()).await?;
    let mut by_issue: HashMap<i64, Vec<_>> = HashMap::new();
    for a in assignees {
        by_issue
            .entry(a.issue_id)
            .or_default()
            .push(users.get(a.user_id)?);
    }
    let mut label_map: HashMap<i64, Vec<_>> = HashMap::new();
    for l in labels {
        label_map
            .entry(l.target_id)
            .or_default()
            .push(label_json(l));
    }
    let notes: HashMap<i64, i64> = notes.into_iter().map(|c| (c.id, c.count)).collect();
    rows.into_iter()
        .map(|i| {
            Ok(api::BoardIssue {
                reference: format!("{}#{}", paths.get(i.project_id)?, i.iid),
                assignees: by_issue.remove(&i.id).unwrap_or_default(),
                labels: label_map.remove(&i.id).unwrap_or_default(),
                milestone: i.milestone_id.and_then(|m| milestones.get(&m).cloned()),
                user_notes_count: notes.get(&i.id).copied().unwrap_or(0),
                id: i.id,
                iid: i.iid,
                project_id: i.project_id,
                title: i.title,
                state: i.state,
                confidential: i.confidential,
                due_date: i.due_date,
                created_at: i.created_at,
                updated_at: i.updated_at,
            })
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    cursor: Option<i64>,
    per_page: Option<i64>,
}

fn board_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 255 || name.chars().any(char::is_control) {
        return Err(BAD);
    }
    Ok(name)
}

// --- Boards -----------------------------------------------------------------------------

async fn index(a: &Authorized, owner: &Owner, page: Page, uri: &OriginalUri) -> Result<Response> {
    let size = page_size(page.per_page)?;
    let after = page.cursor.unwrap_or(0);
    if after < 0 {
        return Err(BAD);
    }
    let rows = db::boards(&a.pool, owner.parent, after, size + 1)
        .await
        .map_err(internal)?;
    let boards = boards_json(&a.pool, owner, a.viewer, rows).await?;
    paged(boards, size, |b| b.id.to_string(), uri)
}

async fn create(a: &Authorized, owner: &Owner, input: api::CreateBoard) -> Result<api::Board> {
    owner.configure()?;
    let name = board_name(&input.name)?;
    let id = db::create(&a.pool, owner.parent, name)
        .await
        .map_err(internal)?;
    board_json(&a.pool, owner, a.viewer, id).await
}

async fn update(
    a: &Authorized,
    owner: &Owner,
    id: i64,
    input: api::UpdateBoard,
) -> Result<api::Board> {
    owner.board(&a.pool, id).await?;
    owner.configure()?;
    let name = input.name.as_deref().map(board_name).transpose()?;
    if name.is_none() && input.hide_backlog_list.is_none() && input.hide_closed_list.is_none() {
        return Err(BAD);
    }
    db::update(
        &a.pool,
        owner.parent,
        id,
        name,
        input.hide_backlog_list,
        input.hide_closed_list,
    )
    .await
    .map_err(internal)?;
    board_json(&a.pool, owner, a.viewer, id).await
}

async fn remove(a: &Authorized, owner: &Owner, id: i64) -> Result<Status> {
    owner.board(&a.pool, id).await?;
    owner.configure()?;
    if !db::delete(&a.pool, owner.parent, id)
        .await
        .map_err(internal)?
    {
        return Err(HIDDEN);
    }
    Ok(Status::NO_CONTENT)
}

async fn project_boards(
    a: Authorized,
    Path(id): Path<String>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let (owner, _) = Owner::project(&a, &id, false).await?;
    index(&a, &owner, page, &uri).await
}
async fn group_boards(
    a: Authorized,
    Path(id): Path<String>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let owner = Owner::group(&a, &id).await?;
    index(&a, &owner, page, &uri).await
}
async fn create_project_board(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::CreateBoard>,
) -> Result<Json<api::Board>> {
    let (owner, _) = Owner::project(&a, &id, true).await?;
    create(&a, &owner, input).await.map(Json)
}
async fn create_group_board(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::CreateBoard>,
) -> Result<Json<api::Board>> {
    let owner = Owner::group(&a, &id).await?;
    create(&a, &owner, input).await.map(Json)
}
async fn project_board(
    a: Authorized,
    Path((id, board)): Path<(String, i64)>,
) -> Result<Json<api::Board>> {
    let (owner, _) = Owner::project(&a, &id, false).await?;
    board_json(&a.pool, &owner, a.viewer, board).await.map(Json)
}
async fn group_board(
    a: Authorized,
    Path((id, board)): Path<(String, i64)>,
) -> Result<Json<api::Board>> {
    let owner = Owner::group(&a, &id).await?;
    board_json(&a.pool, &owner, a.viewer, board).await.map(Json)
}
async fn update_project_board(
    a: Authorized,
    Path((id, board)): Path<(String, i64)>,
    Json(input): Json<api::UpdateBoard>,
) -> Result<Json<api::Board>> {
    let (owner, _) = Owner::project(&a, &id, true).await?;
    update(&a, &owner, board, input).await.map(Json)
}
async fn update_group_board(
    a: Authorized,
    Path((id, board)): Path<(String, i64)>,
    Json(input): Json<api::UpdateBoard>,
) -> Result<Json<api::Board>> {
    let owner = Owner::group(&a, &id).await?;
    update(&a, &owner, board, input).await.map(Json)
}
async fn delete_project_board(
    a: Authorized,
    Path((id, board)): Path<(String, i64)>,
) -> Result<Status> {
    let (owner, _) = Owner::project(&a, &id, true).await?;
    remove(&a, &owner, board).await
}
async fn delete_group_board(
    a: Authorized,
    Path((id, board)): Path<(String, i64)>,
) -> Result<Status> {
    let owner = Owner::group(&a, &id).await?;
    remove(&a, &owner, board).await
}

// --- Lists ------------------------------------------------------------------------------

async fn lists(
    a: &Authorized,
    owner: &Owner,
    board: i64,
    params: FilterParams,
) -> Result<Json<Vec<api::BoardList>>> {
    owner.board(&a.pool, board).await?;
    if params.cursor.is_some() || params.per_page.is_some() {
        return Err(BAD);
    }
    let lists = match params.build(&a.pool).await? {
        Some(f) => lists_of(&a.pool, owner, &filter(&f, a.viewer), &[board]).await?,
        // A username matched nobody: every list is empty.
        None => {
            let mut all = lists_of(&a.pool, owner, &unfiltered(a.viewer), &[board]).await?;
            for l in all.values_mut().flatten() {
                l.issues_count = 0;
            }
            all
        }
    };
    Ok(Json(lists.into_values().next().unwrap_or_default()))
}

async fn one_list(a: &Authorized, owner: &Owner, board: i64, list: i64) -> Result<api::BoardList> {
    let all = lists_of(&a.pool, owner, &unfiltered(a.viewer), &[board]).await?;
    all.into_values()
        .flatten()
        .find(|l| l.id == list)
        .ok_or(HIDDEN)
}

async fn create_list(
    a: &Authorized,
    owner: &Owner,
    board: i64,
    input: api::CreateBoardList,
) -> Result<api::BoardList> {
    let b = owner.board(&a.pool, board).await?;
    owner.configure()?;
    if input.label_id <= 0 {
        return Err(BAD);
    }
    match db::add_list(&a.pool, &b, input.label_id)
        .await
        .map_err(internal)?
    {
        db::AddList::Added(l) => one_list(a, owner, board, l.id).await,
        db::AddList::UnknownLabel => Err(BAD),
        db::AddList::Duplicate => Err(CONFLICT),
    }
}

async fn update_list(
    a: &Authorized,
    owner: &Owner,
    board: i64,
    list: i64,
    input: api::UpdateBoardList,
) -> Result<api::BoardList> {
    owner.board(&a.pool, board).await?;
    let current = db::list(&a.pool, board, list)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    owner.configure()?;
    if input.position < 0 || current.kind != "label" {
        return Err(BAD);
    }
    db::move_list(&a.pool, board, list, input.position)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    one_list(a, owner, board, list).await
}

async fn delete_list(a: &Authorized, owner: &Owner, board: i64, list: i64) -> Result<Status> {
    owner.board(&a.pool, board).await?;
    db::list(&a.pool, board, list)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    owner.configure()?;
    match db::delete_list(&a.pool, board, list)
        .await
        .map_err(internal)?
    {
        Some(true) => Ok(Status::NO_CONTENT),
        Some(false) => Err(BAD),
        None => Err(HIDDEN),
    }
}

/// `p<position>:<id>` or `n:<id>` (an unplaced issue).
fn board_cursor(raw: Option<&str>) -> Result<Option<db::After>> {
    let Some(raw) = raw else { return Ok(None) };
    let (key, id) = raw.split_once(':').ok_or(BAD)?;
    let id = id.parse::<i64>().ok().filter(|v| *v > 0).ok_or(BAD)?;
    let position = match key {
        "n" => None,
        _ => Some(
            key.strip_prefix('p')
                .and_then(|p| p.parse::<i64>().ok())
                .ok_or(BAD)?,
        ),
    };
    Ok(Some(db::After { position, id }))
}

async fn list_issues(
    a: &Authorized,
    owner: &Owner,
    board: i64,
    list: i64,
    params: FilterParams,
    uri: &OriginalUri,
) -> Result<Response> {
    owner.board(&a.pool, board).await?;
    let l = db::list(&a.pool, board, list)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let size = page_size(params.per_page)?;
    let after = board_cursor(params.cursor.as_deref())?;
    let Some(filters) = params.build(&a.pool).await? else {
        return Ok(Json(Vec::<api::BoardIssue>::new()).into_response());
    };
    let spec = db::ListSpec {
        board_id: board,
        kind: l.kind,
        label_id: l.label_id,
    };
    let rows = db::list_issues(
        &a.pool,
        owner.scope,
        &filter(&filters, a.viewer),
        &spec,
        after,
        size + 1,
    )
    .await
    .map_err(internal)?;
    let keys: HashMap<i64, String> = rows
        .iter()
        .map(|r| {
            let key = match r.relative_position {
                Some(p) => format!("p{p}:{}", r.id),
                None => format!("n:{}", r.id),
            };
            (r.id, key)
        })
        .collect();
    let items = cards(&a.pool, rows).await?;
    paged(
        items,
        size,
        |i| keys.get(&i.id).cloned().unwrap_or_default(),
        uri,
    )
}

async fn project_lists(
    a: Authorized,
    Path((id, board)): Path<(String, i64)>,
    Query(params): Query<FilterParams>,
) -> Result<Json<Vec<api::BoardList>>> {
    let (owner, _) = Owner::project(&a, &id, false).await?;
    lists(&a, &owner, board, params).await
}
async fn group_lists(
    a: Authorized,
    Path((id, board)): Path<(String, i64)>,
    Query(params): Query<FilterParams>,
) -> Result<Json<Vec<api::BoardList>>> {
    let owner = Owner::group(&a, &id).await?;
    lists(&a, &owner, board, params).await
}
async fn create_project_list(
    a: Authorized,
    Path((id, board)): Path<(String, i64)>,
    Json(input): Json<api::CreateBoardList>,
) -> Result<Json<api::BoardList>> {
    let (owner, _) = Owner::project(&a, &id, true).await?;
    create_list(&a, &owner, board, input).await.map(Json)
}
async fn create_group_list(
    a: Authorized,
    Path((id, board)): Path<(String, i64)>,
    Json(input): Json<api::CreateBoardList>,
) -> Result<Json<api::BoardList>> {
    let owner = Owner::group(&a, &id).await?;
    create_list(&a, &owner, board, input).await.map(Json)
}
async fn update_project_list(
    a: Authorized,
    Path((id, board, list)): Path<(String, i64, i64)>,
    Json(input): Json<api::UpdateBoardList>,
) -> Result<Json<api::BoardList>> {
    let (owner, _) = Owner::project(&a, &id, true).await?;
    update_list(&a, &owner, board, list, input).await.map(Json)
}
async fn update_group_list(
    a: Authorized,
    Path((id, board, list)): Path<(String, i64, i64)>,
    Json(input): Json<api::UpdateBoardList>,
) -> Result<Json<api::BoardList>> {
    let owner = Owner::group(&a, &id).await?;
    update_list(&a, &owner, board, list, input).await.map(Json)
}
async fn delete_project_list(
    a: Authorized,
    Path((id, board, list)): Path<(String, i64, i64)>,
) -> Result<Status> {
    let (owner, _) = Owner::project(&a, &id, true).await?;
    delete_list(&a, &owner, board, list).await
}
async fn delete_group_list(
    a: Authorized,
    Path((id, board, list)): Path<(String, i64, i64)>,
) -> Result<Status> {
    let owner = Owner::group(&a, &id).await?;
    delete_list(&a, &owner, board, list).await
}
async fn project_list_issues(
    a: Authorized,
    Path((id, board, list)): Path<(String, i64, i64)>,
    Query(params): Query<FilterParams>,
    uri: OriginalUri,
) -> Result<Response> {
    let (owner, _) = Owner::project(&a, &id, false).await?;
    list_issues(&a, &owner, board, list, params, &uri).await
}
async fn group_list_issues(
    a: Authorized,
    Path((id, board, list)): Path<(String, i64, i64)>,
    Query(params): Query<FilterParams>,
    uri: OriginalUri,
) -> Result<Response> {
    let owner = Owner::group(&a, &id).await?;
    list_issues(&a, &owner, board, list, params, &uri).await
}

// --- Moves ------------------------------------------------------------------------------

/// The label and state changes of a move from `from` to `to` (GitLab's
/// `Boards::Issues::MoveService`): label lists swap labels, the closed list closes, leaving
/// it reopens, the backlog has no label of its own.
fn move_patch(
    from: Option<&db::List>,
    to: Option<&db::List>,
    titles: &HashMap<i64, String>,
) -> Result<Patch> {
    let mut patch = Patch::default();
    let (Some(from), Some(to)) = (from, to) else {
        return Ok(patch);
    };
    if from.id == to.id {
        return Ok(patch);
    }
    let title = |l: &db::List| -> Result<Option<String>> {
        match l.label_id {
            Some(id) => titles.get(&id).cloned().map(Some).ok_or(BAD),
            None => Ok(None),
        }
    };
    if let Some(t) = title(to)? {
        patch.add_labels.push(t);
    }
    if let Some(t) = title(from)? {
        patch.remove_labels.push(t);
    }
    if to.kind == "closed" {
        patch.closed = Some(true);
    } else if from.kind == "closed" {
        patch.closed = Some(false);
    }
    Ok(patch)
}

fn neighbour_ids(before: Option<i64>, after: Option<i64>, moved: i64) -> Result<Vec<i64>> {
    let ids: Vec<i64> = before.into_iter().chain(after).collect();
    if ids.iter().any(|id| *id <= 0 || *id == moved) || (ids.len() == 2 && ids[0] == ids[1]) {
        return Err(BAD);
    }
    Ok(ids)
}

/// Apply the label/state patch and the new position in one transaction, serialized
/// with every other position change under the same root namespace.
async fn reposition(
    a: &Authorized,
    scope: &Scope,
    issue: &bigit_db::issues::Issue,
    patch: Option<Patch>,
    before: Option<i64>,
    after: Option<i64>,
) -> Result<()> {
    let wanted = neighbour_ids(before, after, issue.id)?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let projects = db::lock_scope(&mut tx, scope.id).await.map_err(internal)?;
    if !wanted.is_empty() {
        let found = db::visible_neighbours(&mut tx, &projects, &wanted, a.viewer)
            .await
            .map_err(internal)?;
        if found.len() != wanted.len() {
            return Err(BAD);
        }
    }
    if let Some(patch) = patch
        .filter(|p| p.closed.is_some() || !p.add_labels.is_empty() || !p.remove_labels.is_empty())
    {
        service::apply(&mut tx, scope, a.viewer, issue.iid, &patch)
            .await?
            .ok_or(HIDDEN)?;
    }
    if !wanted.is_empty() {
        match db::place(&mut tx, &projects, issue.id, before, after)
            .await
            .map_err(internal)?
        {
            Placement::Placed(_) => {}
            Placement::OutOfOrder => return Err(CONFLICT),
        }
    }
    tx.commit().await.map_err(internal)
}

async fn card_json(pool: &PgPool, id: i64) -> Result<Json<api::BoardIssue>> {
    let row = db::card(pool, id).await.map_err(internal)?;
    cards(pool, vec![row])
        .await?
        .pop()
        .map(Json)
        .ok_or(Status::INTERNAL_SERVER_ERROR)
}

async fn move_issue(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Json(input): Json<api::MoveIssue>,
) -> Result<Json<api::BoardIssue>> {
    let scope = issues::project(&a, &id, true, true).await?;
    let (issue, _) = issues::readable_issue(&a, &scope, iid).await?;
    let board = db::board_for_project(&a.pool, scope.id, input.board_id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if let Some(group) = board.group_id {
        // A group board needs read access to the group as well.
        let g = ns::group(&a.pool, a.viewer, ns::Lookup::Id(group))
            .await
            .map_err(internal)?
            .ok_or(HIDDEN)?;
        if !bigit_core::policy::GroupView::of(g.level, g.limited).can_read() {
            return Err(HIDDEN);
        }
    }
    if !rules::can_admin_issues(scope.level) {
        return Err(DENIED);
    }
    let list = |id: Option<i64>| {
        let pool = a.pool.clone();
        async move {
            match id {
                Some(id) => db::list(&pool, board.id, id)
                    .await
                    .map_err(internal)?
                    .map(Some)
                    .ok_or(BAD),
                None => Ok(None),
            }
        }
    };
    let from = list(input.from_list_id).await?;
    let to = list(input.to_list_id).await?;
    if from.is_some() != to.is_some() {
        return Err(BAD);
    }
    let label_ids: Vec<i64> = from.iter().chain(&to).filter_map(|l| l.label_id).collect();
    let titles: HashMap<i64, String> = db::labels(&a.pool, &label_ids)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|l| (l.id, l.title))
        .collect();
    let patch = move_patch(from.as_ref(), to.as_ref(), &titles)?;
    if input.move_before_id.is_none()
        && input.move_after_id.is_none()
        && patch.closed.is_none()
        && patch.add_labels.is_empty()
        && patch.remove_labels.is_empty()
    {
        return Err(BAD);
    }
    reposition(
        &a,
        &scope,
        &issue,
        Some(patch),
        input.move_before_id,
        input.move_after_id,
    )
    .await?;
    card_json(&a.pool, issue.id).await
}

async fn reorder(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Json(input): Json<api::ReorderIssue>,
) -> Result<Json<api::BoardIssue>> {
    let scope = issues::project(&a, &id, true, true).await?;
    let (issue, _) = issues::readable_issue(&a, &scope, iid).await?;
    if !rules::can_admin_issues(scope.level) {
        return Err(DENIED);
    }
    if input.move_before_id.is_none() && input.move_after_id.is_none() {
        return Err(BAD);
    }
    reposition(
        &a,
        &scope,
        &issue,
        None,
        input.move_before_id,
        input.move_after_id,
    )
    .await?;
    card_json(&a.pool, issue.id).await
}

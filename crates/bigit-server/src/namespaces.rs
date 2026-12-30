use axum::{
    Json, Router,
    extract::{FromRequestParts, OriginalUri, Path, Query},
    http::{HeaderMap, HeaderValue, StatusCode as Status, request::Parts},
    response::{IntoResponse, Response},
};
use bigit_core::policy::{self, Action, Actor, Resource};
use bigit_db::{
    PgPool,
    namespaces::{self as db, Lookup},
};
use bigit_server::contract::{
    self as api, AddMember, CreateGroup, CreateProject, Group, LastPipeline, Member,
    MembersPreview, Project,
};
use serde::{Deserialize, Serialize};

mod avatars;
mod children;
pub(crate) mod clone_urls;
mod groups;
mod lifecycle;
mod people;
pub fn register(mut app: Router) -> Router {
    app = lifecycle::register(app);
    app = groups::register(app);
    app = avatars::register(app);
    app = children::register(app);
    app = people::register(app);
    app = api::project_counts(app, project_counts);
    app = api::groups(app, groups);
    app = api::projects(app, projects);
    app = api::create_group(app, create_group);
    app = api::create_project(app, create_project);
    app = api::group(app, group);
    app = api::project(app, project);
    app = api::group_members(app, group_members);
    app = api::project_members(app, project_members);
    app = api::group_inherited_members(app, group_inherited_members);
    app = api::project_inherited_members(app, project_inherited_members);
    app = api::add_group_member(app, add_group_member);
    app = api::update_group_member(app, update_group_member);
    app = api::update_project_member(app, update_project_member);
    app = api::remove_group_member(app, remove_group_member);
    app = api::remove_project_member(app, remove_project_member);
    api::add_project_member(app, add_project_member)
}

const BAD: Status = Status::BAD_REQUEST;
const HIDDEN: Status = Status::NOT_FOUND;
const DB: Status = Status::INTERNAL_SERVER_ERROR;
type Result<T> = std::result::Result<T, Status>;
pub(crate) struct Authorized {
    sudo: bool,
    mcp: Option<crate::mcp::ActingUser>,
    pub(crate) viewer: i64,
    pub(crate) pool: PgPool,
    window: crate::identity::RateWindow,
}

/// Per-user write limits for content creation (GitLab's application rate limits are the
/// reference; these are per hour and per user). Authentication buckets stay at
/// `Limit::STRICT` in the identity module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bucket {
    Issue,
    Note,
    MergeRequest,
    Upload,
    Reaction,
    /// Markdown previews and task-list toggles.
    Edit,
    /// Search queries (GitLab: 30 per minute for signed-in users).
    Search,
    /// Webhook test and redeliver requests.
    WebhookTest,
    /// Commits written through the API: web editor, wiki pages, snippets, releases.
    Commit,
    /// Snippet creation.
    Snippet,
    /// Project imports (REPO-7).
    Import,
    /// Manual mirror syncs (REPO-8).
    MirrorSync,
    /// Deploy key changes (AUTH-8).
    DeployKey,
    /// User lookups for pickers (`GET /users?search=`).
    UserLookup,
    /// Project and group avatar uploads (decoded and re-encoded on the server).
    Avatar,
    /// Remote images of rendered Markdown, fetched by the server.
    Image,
}

impl Bucket {
    pub(crate) fn limit(self) -> bigit_db::identity::Limit {
        let max = match self {
            Self::Issue => 300,
            Self::Note => 600,
            Self::MergeRequest => 120,
            Self::Upload => 200,
            Self::Reaction => 600,
            Self::Edit => 1200,
            Self::Search => 1800,
            Self::WebhookTest => 60,
            Self::Commit => 600,
            Self::Snippet => 120,
            Self::Import => 30,
            Self::MirrorSync => 60,
            Self::DeployKey => 60,
            Self::UserLookup => 1800,
            Self::Avatar => 60,
            Self::Image => 3600,
        };
        bigit_db::identity::Limit {
            max,
            window_seconds: 3600,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Issue => "issue-create",
            Self::Note => "note-create",
            Self::MergeRequest => "mr-create",
            Self::Upload => "upload-create",
            Self::Reaction => "reaction-create",
            Self::Edit => "markdown-edit",
            Self::Search => "search",
            Self::WebhookTest => "webhook-test",
            Self::Commit => "api-commit",
            Self::Snippet => "snippet-create",
            Self::Import => "project-import",
            Self::MirrorSync => "mirror-sync",
            Self::DeployKey => "deploy-key",
            Self::UserLookup => "user-lookup",
            Self::Avatar => "namespace-avatar",
            Self::Image => "markdown-image",
        }
    }
}

impl Authorized {
    pub(crate) fn project_ids(&self) -> Option<&[i64]> {
        self.mcp.as_ref()?.0.project_ids.as_deref()
    }
    pub(crate) fn group_ids(&self) -> Option<&[i64]> {
        self.mcp.as_ref()?.0.group_ids.as_deref()
    }
    /// Whether the request comes from a browser session in sudo mode (never a token).
    pub(crate) fn sudo(&self) -> bool {
        self.sudo
    }
    /// Acts as `viewer` outside a request (e.g. "merge when pipeline succeeds").
    pub(crate) fn for_user(pool: PgPool, viewer: i64) -> Self {
        Self {
            sudo: false,
            mcp: None,
            viewer,
            pool,
            window: Default::default(),
        }
    }
    /// Count one write against the viewer's bucket; 429 with `Retry-After` when exhausted.
    pub(crate) async fn limit(&self, bucket: Bucket) -> Result<()> {
        let key = bigit_crypto::digest(&format!("{}|user|{}", bucket.name(), self.viewer));
        let window = bigit_db::identity::throttle(&self.pool, &format!("{key:x?}"), bucket.limit())
            .await
            .map_err(|_| DB)?;
        let allowed = window.allowed;
        let _ = self.window.set(window);
        if allowed {
            Ok(())
        } else {
            Err(Status::TOO_MANY_REQUESTS)
        }
    }
}

impl<S: Sync> FromRequestParts<S> for Authorized {
    type Rejection = Status;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self> {
        let pool = parts.extensions.get::<PgPool>().ok_or(DB)?.clone();
        // Sessions and personal access tokens are resolved by the identity extractor (one
        // place for CSRF, Origin, scopes, expiry and enrollment). Without any credential
        // the resource is hidden; a rejected token keeps its 401.
        let token = crate::tokens::presented(&parts.headers).is_some();
        let (viewer, sudo) = crate::identity::authenticated(parts).await.map_err(|s| {
            if s == Status::UNAUTHORIZED && !token {
                HIDDEN
            } else {
                s
            }
        })?;
        let action = if !matches!(
            parts.method,
            axum::http::Method::GET | axum::http::Method::HEAD
        ) {
            Action::Create
        } else {
            Action::Read
        };
        let window = parts
            .extensions
            .get::<crate::identity::RateWindow>()
            .cloned()
            .unwrap_or_default();
        policy::can(Actor::NonMember, action, Resource::Account)
            .then_some(Self {
                viewer,
                mcp: parts.extensions.get().cloned(),
                pool,
                sudo,
                window,
            })
            .ok_or(HIDDEN)
    }
}

fn authorize(level: i16, internal: bool, action: Action) -> Result<()> {
    let actor = Actor::from_level(level);
    let resource = if internal {
        Resource::InternalProject
    } else {
        Resource::Namespace
    };
    if !policy::can(actor, Action::Read, resource) {
        return Err(HIDDEN);
    }
    if matches!(action, Action::Read) || policy::can(actor, action, Resource::Namespace) {
        Ok(())
    } else {
        Err(Status::FORBIDDEN)
    }
}
/// Succeeds only if `viewer` may read the group or project; anything hidden is 404.
pub(crate) async fn readable(pool: &PgPool, viewer: i64, kind: &str, id: i64) -> Result<()> {
    let auth = Authorized::for_user(pool.clone(), viewer);
    auth.source(kind, &id.to_string(), Action::Read)
        .await
        .map(|_| ())
}

impl Authorized {
    pub(crate) async fn repository(&self, id: &str, minimum: i16) -> Result<db::Project> {
        let project = self.project(lookup(id)?, Action::Read).await?;
        if project.level < 20 && project.visibility != "internal" {
            return Err(HIDDEN);
        }
        if minimum > 20 && project.level < minimum {
            return Err(Status::FORBIDDEN);
        }
        if minimum > 20 && project.archived {
            return Err(Status::CONFLICT);
        }
        Ok(project)
    }
    /// A group the viewer may see at all: a role on it, or limited visibility through a
    /// direct membership inside it (`policy::GroupView`). Only read endpoints that hold
    /// nothing beyond what limited viewers may see use this; everything else goes through
    /// [`Self::group`], which still requires a role.
    pub(crate) async fn visible_group(&self, key: Lookup<'_>) -> Result<db::Group> {
        let row = db::group(&self.pool, self.viewer, key)
            .await
            .map_err(|_| DB)?
            .ok_or(HIDDEN)?;
        if policy::GroupView::of(row.level, row.limited).can_read() {
            Ok(row)
        } else {
            Err(HIDDEN)
        }
    }
    async fn group(&self, key: Lookup<'_>, action: Action) -> Result<db::Group> {
        let row = db::group(&self.pool, self.viewer, key)
            .await
            .map_err(|_| DB)?
            .ok_or(HIDDEN)?;
        authorize(row.level, false, action)?;
        Ok(row)
    }
    async fn project(&self, key: Lookup<'_>, action: Action) -> Result<db::Project> {
        let row = db::project(&self.pool, self.viewer, key)
            .await
            .map_err(|_| DB)?
            .ok_or(HIDDEN)?;
        if row.archived && matches!(action, Action::ManageMembers) {
            authorize(row.level, row.visibility == "internal", Action::Read)?;
            return Err(Status::CONFLICT);
        }
        authorize(row.level, row.visibility == "internal", action)?;
        Ok(row)
    }
    /// The viewer's personal namespace, if `id` is it. Nobody else creates projects there.
    async fn own_namespace(&self, id: i64) -> Result<Option<db::Parent>> {
        let own = db::personal_namespace(&self.pool, self.viewer)
            .await
            .map_err(|_| DB)?;
        Ok(own.filter(|n| n.namespace_id == id))
    }
    async fn source(&self, kind: &str, key: &str, action: Action) -> Result<i64> {
        let key = lookup(key)?;
        match kind {
            "group" => Ok(self.group(key, action).await?.id),
            "project" => Ok(self.project(key, action).await?.id),
            _ => Err(HIDDEN),
        }
    }
}
fn valid_segment(s: &str) -> bool {
    (1..=63).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}
pub(crate) fn lookup(s: &str) -> Result<Lookup<'_>> {
    if let Ok(id) = s.parse::<i64>() {
        return (id > 0).then_some(Lookup::Id(id)).ok_or(HIDDEN);
    }
    if s.len() > 703 || s.split('/').count() > 11 || !s.split('/').all(valid_segment) {
        return Err(HIDDEN);
    }
    Ok(Lookup::Path(s))
}
fn validate(name: &str, path: &str) -> Result<()> {
    if name.trim() != name
        || name.is_empty()
        || name.chars().count() > 128
        || name.chars().any(char::is_control)
        || !valid_segment(path)
        || path.bytes().all(|b| b.is_ascii_digit())
        || matches!(
            path,
            "api"
                | "dashboard"
                | "login"
                | "invite"
                | "admin"
                | "groups"
                | "projects"
                | "explore"
                | "search"
                | "password"
                | "favicon"
                | "users"
                | "new"
        )
    {
        return Err(BAD);
    }
    Ok(())
}
fn group_json(g: db::Group) -> Group {
    Group {
        access_level: g.level,
        require_2fa: g.require_2fa,
        grace_days: g.grace_days,
        id: g.id,
        namespace_id: g.namespace_id,
        name: g.name,
        full_path: g.full_path,
        parent_id: g.parent_id,
        description: g.description,
        limited: g.limited,
        avatar_path: g.avatar_path,
        members: None,
    }
}
fn project_json(p: db::Project) -> Project {
    let http_url_to_repo = Some(clone_urls::http(&p.full_path));
    let ssh_url_to_repo = Some(clone_urls::ssh(&p.full_path));
    Project {
        default_branch: p.default_branch,
        archived: p.archived,
        access_level: p.level,
        id: p.id,
        namespace_id: p.namespace_id,
        name: p.name,
        full_path: p.full_path,
        visibility: p.visibility,
        description: p.description,
        merge_method: p.merge_method,
        squash_option: p.squash_option,
        only_allow_merge_if_all_discussions_are_resolved: p.only_merge_if_threads_resolved,
        reset_approvals_on_push: p.reset_approvals_on_push,
        remove_source_branch_after_merge: p.remove_source_branch_default,
        only_allow_merge_if_pipeline_succeeds: p.only_merge_if_pipeline_succeeds,
        allow_merge_on_skipped_pipeline: p.allow_merge_on_skipped_pipeline,
        wiki_enabled: p.wiki_enabled,
        snippets_enabled: p.snippets_enabled,
        http_url_to_repo,
        ssh_url_to_repo,
        avatar_path: p.avatar_path,
        members: None,
        last_pipeline: None,
    }
}

/// Avatars shown on a list row.
const PREVIEW_MEMBERS: i64 = 5;

/// Fills `members` of listed projects (`kind` "project") or groups in one query.
pub(crate) async fn attach_members<T>(
    pool: &PgPool,
    kind: &str,
    items: &mut [T],
    id: impl Fn(&T) -> i64,
    slot: impl Fn(&mut T) -> &mut Option<MembersPreview>,
) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = items.iter().map(&id).collect();
    let mut found: std::collections::HashMap<i64, MembersPreview> = Default::default();
    for row in db::members_preview(pool, kind, &ids, PREVIEW_MEMBERS)
        .await
        .map_err(|_| DB)?
    {
        found
            .entry(row.source_id)
            .or_insert_with(|| MembersPreview {
                count: row.total,
                users: Vec::new(),
            })
            .users
            .push(bigit_server::planning::UserRef {
                id: row.user_id,
                username: row.username,
                name: row.name,
                avatar_path: row.avatar_path,
                is_bot: row.is_bot,
            });
    }
    for item in items.iter_mut() {
        let key = id(item);
        *slot(item) = Some(found.remove(&key).unwrap_or(MembersPreview {
            count: 0,
            users: Vec::new(),
        }));
    }
    Ok(())
}

/// Listed projects with what their rows show: member avatars and the newest pipeline of
/// the default branch. One query each, however many projects there are. MCP clients get no
/// pipelines here: their tokens need `pipelines:read` for those, and this list does not.
async fn project_rows(a: &Authorized, rows: Vec<db::Project>) -> Result<Vec<Project>> {
    let mut items: Vec<Project> = rows.into_iter().map(project_json).collect();
    if items.is_empty() {
        return Ok(items);
    }
    attach_members(&a.pool, "project", &mut items, |p| p.id, |p| &mut p.members).await?;
    if a.mcp.is_some() {
        return Ok(items);
    }
    let ids: Vec<i64> = items.iter().map(|p| p.id).collect();
    let mut found: std::collections::HashMap<i64, LastPipeline> =
        bigit_db::ci::latest_for_projects(&a.pool, a.viewer, &ids)
            .await
            .map_err(|_| DB)?
            .into_iter()
            .map(|p| {
                let last = LastPipeline {
                    id: p.id,
                    status: p.status,
                    warnings: p.warnings,
                };
                (p.project_id, last)
            })
            .collect();
    for item in &mut items {
        item.last_pipeline = found.remove(&item.id);
    }
    Ok(items)
}
fn member_json(m: db::Member) -> Member {
    Member {
        user_id: m.user_id,
        username: m.username,
        name: m.name,
        avatar_path: m.avatar_path,
        is_bot: m.is_bot,
        access_level: m.access_level,
    }
}

async fn create_group(a: Authorized, Json(input): Json<CreateGroup>) -> Result<Json<Group>> {
    validate(&input.name, &input.path)?;
    let parent = match input.parent_id {
        Some(id) => {
            let g = a.group(Lookup::Id(id), Action::Create).await?;
            if g.depth >= 10 {
                return Err(BAD);
            }
            Some(g)
        }
        None => None,
    };
    db::create_group(&a.pool, a.viewer, parent, input.name, &input.path)
        .await
        .map(|g| Json(group_json(g)))
        .map_err(|e| {
            if db::is_conflict(&e) {
                Status::CONFLICT
            } else {
                DB
            }
        })
}
async fn create_project(a: Authorized, Json(input): Json<CreateProject>) -> Result<Json<Project>> {
    let import = match input.import_url.as_deref() {
        Some(url) => {
            if input.initialize_with_readme == Some(true)
                || input.gitignore.is_some()
                || input.license.is_some()
            {
                return Err(BAD);
            }
            Some(crate::imports::request(&a, "url", url, None, None).await?)
        }
        None => None,
    };
    let (project, _) = new_project(
        &a,
        NewProject {
            name: input.name,
            path: input.path,
            namespace_id: input.namespace_id,
            visibility: input.visibility,
            readme: input.initialize_with_readme.unwrap_or(false),
            gitignore: input.gitignore,
            license: input.license,
        },
        import,
    )
    .await?;
    Ok(Json(project))
}

pub(crate) struct NewProject {
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) namespace_id: i64,
    pub(crate) visibility: String,
    pub(crate) readme: bool,
    pub(crate) gitignore: Option<String>,
    pub(crate) license: Option<String>,
}

/// Creates a project (and its repository) where the viewer may create projects; with an
/// import, the import is queued in the same transaction.
pub(crate) async fn new_project(
    a: &Authorized,
    input: NewProject,
    import: Option<crate::imports::Request>,
) -> Result<(Project, Option<i64>)> {
    validate(&input.name, &input.path)?;
    if !matches!(input.visibility.as_str(), "private" | "internal") {
        return Err(BAD);
    }
    let parent = match a.own_namespace(input.namespace_id).await? {
        Some(own) => own,
        None => a
            .group(Lookup::Namespace(input.namespace_id), Action::Create)
            .await?
            .into(),
    };
    if !matches!(
        input.gitignore.as_deref(),
        None | Some("Rust" | "Node" | "Python")
    ) || !matches!(input.license.as_deref(), None | Some("MIT" | "Apache-2.0"))
    {
        return Err(BAD);
    }
    let account = bigit_db::identity::account(&a.pool, a.viewer)
        .await
        .map_err(|_| DB)?;
    // An imported repository starts empty.
    let seed = import.is_none().then(|| bigit_git::repo::Seed {
        name: input.name.clone(),
        readme: input.readme,
        license: input.license,
        gitignore: input.gitignore,
        username: account.username,
        email: account.email,
    });
    let (project, mut tx) = db::begin_project(
        &a.pool,
        a.viewer,
        parent,
        input.name,
        &input.path,
        input.visibility,
    )
    .await
    .map_err(|e| {
        if db::is_conflict(&e) {
            Status::CONFLICT
        } else {
            DB
        }
    })?;
    let id = project.id;
    crate::refs::storage::run(move || {
        #[cfg(test)]
        let isolated = tempfile::tempdir().map_err(|_| DB)?;
        #[cfg(test)]
        let root = isolated.path().to_path_buf();
        #[cfg(not(test))]
        let root = bigit_git::repo::root();
        bigit_git::repo::initialize(&root, id, seed.as_ref()).map_err(|_| DB)?;
        Ok(())
    })
    .await?;
    let import = match import {
        Some(request) => Some(crate::imports::queue(&mut tx, a.viewer, id, request).await?),
        None => None,
    };
    tx.commit().await.map_err(|_| DB)?;
    Ok((project_json(project), import))
}
async fn group(a: Authorized, Path(id): Path<String>) -> Result<Response> {
    groups::get(a, id).await
}
async fn project(a: Authorized, Path(id): Path<String>) -> Result<Response> {
    lifecycle::get(a, id).await
}

#[derive(Deserialize, Default)]
struct Page {
    cursor: Option<i64>,
    per_page: Option<i64>,
}
impl Page {
    fn bounds(&self) -> Result<(i64, i64)> {
        let cursor = self.cursor.unwrap_or(0);
        let size = self.per_page.unwrap_or(20);
        if cursor < 0 || !(1..=100).contains(&size) {
            return Err(BAD);
        }
        Ok((cursor, size + 1))
    }
    fn response<T: Serialize>(
        &self,
        mut page: Vec<T>,
        id: impl FnOnce(&T) -> i64,
        uri: OriginalUri,
    ) -> Result<Response> {
        let mut headers = HeaderMap::new();
        let size = self.per_page.unwrap_or(20) as usize;
        if page.len() > size {
            page.truncate(size);
            let cursor = id(page.last().ok_or(DB)?);
            headers.insert("x-next-cursor", HeaderValue::from(cursor));
            // The filters stay on the next page.
            let filters: String = uri
                .0
                .query()
                .unwrap_or_default()
                .split('&')
                .filter(|p| {
                    !p.is_empty() && !p.starts_with("cursor=") && !p.starts_with("per_page=")
                })
                .map(|p| format!("{p}&"))
                .collect();
            let link = format!(
                "<{}?{filters}per_page={size}&cursor={cursor}>; rel=\"next\"",
                uri.0.path()
            );
            headers.insert("link", HeaderValue::from_str(&link).map_err(|_| BAD)?);
        }
        Ok((headers, Json(page)).into_response())
    }
}
async fn groups(a: Authorized, Query(page): Query<Page>, uri: OriginalUri) -> Result<Response> {
    let (after, limit) = page.bounds()?;
    let rows = db::groups(&a.pool, a.viewer, after, limit, a.group_ids())
        .await
        .map_err(|_| DB)?;
    let mut items: Vec<Group> = rows.into_iter().map(group_json).collect();
    attach_members(&a.pool, "group", &mut items, |g| g.id, |g| &mut g.members).await?;
    page.response(items, |g| g.id, uri)
}
#[derive(Deserialize, Default)]
struct ProjectQuery {
    personal: Option<bool>,
    membership: Option<bool>,
    archived: Option<bool>,
    search: Option<String>,
    cursor: Option<i64>,
    per_page: Option<i64>,
}
async fn projects(
    a: Authorized,
    Query(q): Query<ProjectQuery>,
    uri: OriginalUri,
) -> Result<Response> {
    let page = Page {
        cursor: q.cursor,
        per_page: q.per_page,
    };
    let (after, limit) = page.bounds()?;
    let pattern = q
        .search
        .as_deref()
        .map(crate::issues::contains_pattern)
        .transpose()?;
    let mut ids = a.project_ids().map(<[i64]>::to_vec);
    if q.personal == Some(true) {
        let mut own = db::personal_projects(&a.pool, a.viewer)
            .await
            .map_err(|_| DB)?;
        if let Some(allowed) = &ids {
            own.retain(|id| allowed.contains(id));
        }
        ids = Some(own);
    }
    let filter = db::ProjectFilter {
        ids: ids.as_deref(),
        member: q.membership == Some(true),
        archived: q.archived,
        pattern: pattern.as_deref(),
    };
    let rows = db::projects(&a.pool, a.viewer, after, limit, &filter)
        .await
        .map_err(|_| DB)?;
    let items = project_rows(&a, rows).await?;
    page.response(items, |p| p.id, uri)
}

async fn project_counts(a: Authorized) -> Result<Json<api::ProjectCounts>> {
    let n = db::project_counts(&a.pool, a.viewer)
        .await
        .map_err(|_| DB)?;
    Ok(Json(api::ProjectCounts {
        all: n.all,
        personal: n.personal,
        member: n.member,
        inactive: n.inactive,
    }))
}

/// The project or group whose members the viewer may list. Group members are listed to
/// limited viewers too (GitLab `read_group_member` comes with `read_group`); project members
/// need a role or an internal project.
async fn members_of(kind: &str, a: &Authorized, key: &str) -> Result<i64> {
    if kind == "group" {
        Ok(a.visible_group(lookup(key)?).await?.id)
    } else {
        a.source(kind, key, Action::Read).await
    }
}
async fn members(
    kind: &str,
    a: Authorized,
    key: String,
    page: Page,
    uri: OriginalUri,
) -> Result<Response> {
    let id = members_of(kind, &a, &key).await?;
    let (after, limit) = page.bounds()?;
    let rows = db::members(&a.pool, kind, id, after, limit)
        .await
        .map_err(|_| DB)?;
    page.response(
        rows.into_iter().map(member_json).collect(),
        |m| m.user_id,
        uri,
    )
}
async fn inherited_members(
    kind: &str,
    a: Authorized,
    key: String,
    page: Page,
    uri: OriginalUri,
) -> Result<Response> {
    let id = members_of(kind, &a, &key).await?;
    let (after, limit) = page.bounds()?;
    let rows = db::inherited_members(&a.pool, kind, id, after, limit)
        .await
        .map_err(|_| DB)?;
    let items = rows
        .into_iter()
        .map(|m| api::InheritedMember {
            user_id: m.user_id,
            username: m.username,
            name: m.name,
            avatar_path: m.avatar_path,
            access_level: m.access_level,
            source: api::MemberSource {
                id: m.group_id,
                name: m.group_name,
                full_path: m.group_path,
            },
        })
        .collect();
    page.response(items, |m| m.user_id, uri)
}
async fn add_member(
    kind: &str,
    a: Authorized,
    key: String,
    input: AddMember,
) -> Result<Json<Member>> {
    let id = a.source(kind, &key, Action::ManageMembers).await?;
    if input.user_id <= 0 || Actor::from_level(input.access_level) == Actor::NonMember {
        return Err(BAD);
    }
    let row = db::add_member(
        &a.pool,
        a.viewer,
        kind,
        id,
        input.user_id,
        input.access_level,
    )
    .await
    .map_err(|e| {
        if db::is_conflict(&e) {
            Status::CONFLICT
        } else {
            DB
        }
    })?
    .ok_or(HIDDEN)?;
    Ok(Json(member_json(row)))
}
async fn group_members(
    a: Authorized,
    Path(key): Path<String>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    members("group", a, key, page, uri).await
}
async fn project_members(
    a: Authorized,
    Path(key): Path<String>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    members("project", a, key, page, uri).await
}
async fn group_inherited_members(
    a: Authorized,
    Path(key): Path<String>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    inherited_members("group", a, key, page, uri).await
}
async fn project_inherited_members(
    a: Authorized,
    Path(key): Path<String>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    inherited_members("project", a, key, page, uri).await
}
async fn add_group_member(
    a: Authorized,
    Path(key): Path<String>,
    Json(input): Json<AddMember>,
) -> Result<Json<Member>> {
    add_member("group", a, key, input).await
}
async fn add_project_member(
    a: Authorized,
    Path(key): Path<String>,
    Json(input): Json<AddMember>,
) -> Result<Json<Member>> {
    add_member("project", a, key, input).await
}

async fn change_member(
    a: Authorized,
    kind: &str,
    (id, user): (i64, i64),
    level: Option<i16>,
) -> Result<Json<Member>> {
    a.source(kind, &id.to_string(), Action::ManageMembers)
        .await?;
    if user == a.viewer
        || user < 1
        || level.is_some_and(|n| Actor::from_level(n) == Actor::NonMember)
    {
        return Err(BAD);
    }
    db::change_member(&a.pool, a.viewer, kind, id, user, level)
        .await
        .map_err(|_| DB)?
        .map(|row| Json(member_json(row)))
        .ok_or(HIDDEN)
}
async fn update_group_member(
    a: Authorized,
    Path(ids): Path<(i64, i64)>,
    Json(body): Json<api::UpdateMember>,
) -> Result<Json<Member>> {
    change_member(a, "group", ids, Some(body.access_level)).await
}
async fn remove_group_member(a: Authorized, Path(ids): Path<(i64, i64)>) -> Result<Status> {
    let _ = change_member(a, "group", ids, None).await?;
    Ok(Status::NO_CONTENT)
}
async fn update_project_member(
    a: Authorized,
    Path(ids): Path<(i64, i64)>,
    Json(body): Json<api::UpdateMember>,
) -> Result<Json<Member>> {
    change_member(a, "project", ids, Some(body.access_level)).await
}
async fn remove_project_member(a: Authorized, Path(ids): Path<(i64, i64)>) -> Result<Status> {
    let _ = change_member(a, "project", ids, None).await?;
    Ok(Status::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn path_validation() {
        for path in [
            "",
            "../root",
            "/root",
            "a/b",
            "api",
            "1",
            "x.git",
            "ab\0",
            "-a",
            "a\\b",
            // Top-level UI routes (docs/FRONTEND.md).
            "dashboard",
            "login",
            "invite",
            "password",
            "explore",
            "search",
            "groups",
            "projects",
        ] {
            assert!(validate("Name", path).is_err());
        }
        assert!(validate("Team One", "team-1").is_ok());
        assert!(lookup("a/../../b").is_err());
    }
    #[test]
    fn visibility_and_role_thresholds() {
        for level in [0, 10, 20, 30, 40, 50] {
            assert_eq!(authorize(level, false, Action::Read).is_ok(), level >= 10);
            assert!(authorize(level, true, Action::Read).is_ok());
            assert_eq!(authorize(level, false, Action::Create).is_ok(), level >= 40);
            assert_eq!(
                authorize(level, false, Action::ManageMembers).is_ok(),
                level == 50
            );
        }
        assert_eq!(authorize(0, false, Action::ManageMembers), Err(HIDDEN));
    }
}

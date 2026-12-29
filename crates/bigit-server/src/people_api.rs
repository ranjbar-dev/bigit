//! API contract of user profiles: `/api/v1/users/{username}` and below.
use axum::{
    Router,
    handler::Handler,
    routing::{get, method_routing::MethodRouter},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

use crate::contract::{Group, Project};

/// The public part of an account.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct UserProfile {
    pub id: i64,
    pub username: String,
    pub name: String,
    pub avatar_path: Option<String>,
    pub is_bot: bool,
    /// `active` or `blocked`.
    pub state: String,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ContributionDay {
    /// `YYYY-MM-DD` (UTC).
    pub date: String,
    pub count: i64,
}

/// Issues, merge requests, pushes and comments per day that the caller can see.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct ContributionCalendar {
    pub from: String,
    pub to: String,
    pub total: i64,
    /// Days without contributions are left out.
    pub days: Vec<ContributionDay>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ActivityProject {
    pub id: i64,
    pub name: String,
    pub full_path: String,
}

/// A branch or tag changed by a push.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct ActivityRef {
    pub name: String,
    /// `branch` or `tag`.
    pub kind: String,
    /// `created`, `pushed` or `removed`.
    pub change: String,
    /// The previous commit, unless created.
    pub before: Option<String>,
    /// The new commit, unless removed.
    pub after: Option<String>,
    /// Title of the new commit, when it still exists.
    pub title: Option<String>,
    /// The push added more commits than the new one.
    pub more: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ActivityEvent {
    pub id: i64,
    /// `pushed`, `opened`, `closed`, `reopened`, `merged`, `approved` or `commented`.
    pub action: String,
    /// `push`, `issue` or `merge_request` (for a comment: what it is on).
    pub target_type: String,
    pub created_at: String,
    pub project: ActivityProject,
    /// Number and title of the issue or merge request.
    pub iid: Option<i64>,
    pub title: Option<String>,
    /// The comment.
    pub note_id: Option<i64>,
    /// The changed refs of a push, at most three.
    pub refs: Vec<ActivityRef>,
}

macro_rules! endpoint {
    ($name:ident,$path:literal,$body:ty,[$($query:tt)*]) => {
        #[utoipa::path(get, path = $path,
            params(("username" = String, Path), $($query)*),
            responses(
                (status = 200, body = $body),
                (status = 400, description = "Invalid input"),
                (status = 401, description = "Authentication required"),
                (status = 404, description = "Not found")
            ))]
        pub fn $name<H, T>(router: Router, handler: H) -> Router
        where
            H: Handler<T, ()>,
            T: 'static,
        {
            let route: MethodRouter = get(handler);
            router.route($path, route)
        }
    };
}

endpoint!(user_profile, "/api/v1/users/{username}", UserProfile, []);
endpoint!(
    user_calendar,
    "/api/v1/users/{username}/calendar",
    ContributionCalendar,
    []
);
endpoint!(user_events, "/api/v1/users/{username}/events", [ActivityEvent], [
    ("cursor" = Option<i64>, Query, description = "Continue before this event"),
    ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)
]);
endpoint!(user_projects, "/api/v1/users/{username}/projects", [Project], [
    ("contributed" = Option<bool>, Query, description = "Projects the person contributed to in the last year instead of their personal projects"),
    ("cursor" = Option<i64>, Query),
    ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)
]);
endpoint!(user_groups, "/api/v1/users/{username}/groups", [Group], [
    ("cursor" = Option<i64>, Query),
    ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)
]);

#[derive(OpenApi)]
#[openapi(
    paths(user_profile, user_calendar, user_events, user_projects, user_groups),
    components(schemas(
        UserProfile,
        ContributionDay,
        ContributionCalendar,
        ActivityProject,
        ActivityRef,
        ActivityEvent
    ))
)]
pub struct PeopleApi;

//! HTTP contract for notifications (M3): issue and merge request subscriptions, one-click
//! unsubscribe from notification emails, the list of per-group and per-project level
//! overrides, and the realtime event stream.
use axum::{
    Router,
    handler::Handler,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

/// Whether the caller receives notifications about an issue or merge request beyond
/// their notification level: an explicit choice, or participation by default.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Subscription {
    pub subscribed: bool,
}

/// A group or project whose notification level differs from `global` (inherit).
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NotificationOverride {
    /// `group` or `project`
    pub source_type: String,
    pub source_id: i64,
    /// `watch`, `participating`, `mention` or `disabled`
    pub level: String,
    pub name: String,
    pub full_path: String,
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
    issue_subscription,
    get,
    "/api/v1/projects/{id}/issues/{iid}/subscription",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = Subscription),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    subscribe_issue,
    post,
    "/api/v1/projects/{id}/issues/{iid}/subscribe",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = Subscription),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    unsubscribe_issue,
    post,
    "/api/v1/projects/{id}/issues/{iid}/unsubscribe",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = Subscription),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    merge_request_subscription,
    get,
    "/api/v1/projects/{id}/merge_requests/{iid}/subscription",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = Subscription),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    subscribe_merge_request,
    post,
    "/api/v1/projects/{id}/merge_requests/{iid}/subscribe",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = Subscription),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    unsubscribe_merge_request,
    post,
    "/api/v1/projects/{id}/merge_requests/{iid}/unsubscribe",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = Subscription),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    email_unsubscribe,
    post,
    "/api/v1/notifications/unsubscribe/{token}",
    params((
        "token" = String,
        Path,
        description = "Token from the List-Unsubscribe header of a notification email"
    )),
    responses(
        (
            status = 204,
            description = "Unsubscribed from the issue or merge request the email was about"
        ),
        (
            status = 404,
            description = "Unknown, altered or expired token"
        ),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(notification_overrides,get,"/api/v1/user/notification_settings/overrides",params(("cursor"=Option<String>,Query,description="X-Next-Cursor of the previous page (`group:<id>` or `project:<id>`)"),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[NotificationOverride]),(status=400,description="Invalid input"),(status=401,description="Authentication required")));
endpoint!(
    event_stream,
    get,
    "/-/events/stream",
    params((
        "topics" = String,
        Query,
        description = "Comma-separated: `issue:<id>`, `mr:<id>`, `todos` (at most 50)"
    )),
    responses(
        (
            status = 200,
            description = "Server-sent events: `ready`, `update` and `resync`",
            content_type = "text/event-stream",
            body = String
        ),
        (status = 400, description = "Malformed or unsupported topic"),
        (status = 401, description = "Session required"),
        (status = 429, description = "Too many open streams")
    )
);

#[derive(OpenApi)]
#[openapi(
    paths(
        issue_subscription,
        subscribe_issue,
        unsubscribe_issue,
        merge_request_subscription,
        subscribe_merge_request,
        unsubscribe_merge_request,
        email_unsubscribe,
        notification_overrides,
        event_stream
    ),
    components(schemas(Subscription, NotificationOverride))
)]
pub struct NotificationApi;

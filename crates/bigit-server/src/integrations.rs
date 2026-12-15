//! HTTP contract for webhooks (HOOK-1), the outbound request allowlist (ADM-3) and search
//! (SRCH-1, SRCH-2). Field names follow GitLab's REST API where it has an equivalent.
use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, patch, post, put},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

/// A project or group webhook. The secret token is write-only and never returned.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Hook {
    pub id: i64,
    pub url: String,
    pub name: String,
    pub description: String,
    /// Set for project hooks.
    pub project_id: Option<i64>,
    /// Set for group hooks.
    pub group_id: Option<i64>,
    pub push_events: bool,
    pub tag_push_events: bool,
    pub issues_events: bool,
    pub confidential_issues_events: bool,
    pub merge_requests_events: bool,
    pub note_events: bool,
    pub confidential_note_events: bool,
    pub pipeline_events: bool,
    pub job_events: bool,
    /// Branch filter for push events (empty: all branches).
    pub push_events_branch_filter: String,
    /// `wildcard`, `regex` or `all_branches`
    pub branch_filter_strategy: String,
    /// Disabled hooks receive nothing (tests still run).
    pub active: bool,
    /// `executable`, `temporarily_disabled` (paused after 4 consecutive failures) or
    /// `disabled` (after 40; saving or a successful test re-enables it)
    pub alert_status: String,
    pub disabled_until: Option<String>,
    /// Consecutive failed deliveries.
    pub recent_failures: i32,
    pub created_at: String,
    pub updated_at: String,
}

/// Create a hook. Events default to GitLab's defaults (push only).
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateHook {
    /// `https://` URL (plain `http://` only for allowlisted destinations).
    pub url: String,
    /// Signing secret, 8 to 256 characters. Write-only.
    pub token: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub push_events: Option<bool>,
    pub tag_push_events: Option<bool>,
    pub issues_events: Option<bool>,
    pub confidential_issues_events: Option<bool>,
    pub merge_requests_events: Option<bool>,
    pub note_events: Option<bool>,
    pub confidential_note_events: Option<bool>,
    pub pipeline_events: Option<bool>,
    pub job_events: Option<bool>,
    pub push_events_branch_filter: Option<String>,
    pub branch_filter_strategy: Option<String>,
    pub active: Option<bool>,
}

/// Change a hook; omitted fields keep their value. Saving re-enables a hook that was
/// disabled for failures.
#[derive(Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateHook {
    pub url: Option<String>,
    /// A new signing secret.
    pub token: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub push_events: Option<bool>,
    pub tag_push_events: Option<bool>,
    pub issues_events: Option<bool>,
    pub confidential_issues_events: Option<bool>,
    pub merge_requests_events: Option<bool>,
    pub note_events: Option<bool>,
    pub confidential_note_events: Option<bool>,
    pub pipeline_events: Option<bool>,
    pub job_events: Option<bool>,
    pub push_events_branch_filter: Option<String>,
    pub branch_filter_strategy: Option<String>,
    pub active: Option<bool>,
}

/// One delivery attempt in a hook's log.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HookDelivery {
    pub id: i64,
    pub hook_id: i64,
    /// `X-BiGit-Delivery`: the same for every attempt and redelivery of one event.
    pub delivery_uuid: String,
    /// The event field, e.g. `push_events`.
    pub event: String,
    /// `X-BiGit-Event`, e.g. `Push Hook`.
    pub event_name: String,
    /// `event`, `retry`, `redelivery` or `test`
    pub trigger: String,
    pub attempt: i32,
    /// `pending`, `succeeded` or `failed`
    pub status: String,
    pub url: String,
    pub response_status: Option<i32>,
    /// Why the attempt failed without a usable response: `blocked`, `invalid_url`, `dns`,
    /// `connect`, `tls`, `timeout`, `protocol`, `redirects`, `http_status`,
    /// `rate_limited`, `hook_disabled` or `hook_paused`.
    pub error_class: Option<String>,
    pub duration_ms: Option<i32>,
    pub created_at: String,
    pub delivered_at: Option<String>,
}

/// A delivery with the request and (truncated) response.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HookDeliveryDetail {
    #[serde(flatten)]
    pub delivery: HookDelivery,
    /// Request headers; signature values are redacted.
    #[schema(value_type = Object)]
    pub request_headers: serde_json::Value,
    /// The exact body that was sent.
    pub request_body: String,
    #[schema(value_type = Option<Object>)]
    pub response_headers: Option<serde_json::Value>,
    /// The first 16 KiB of the response body.
    pub response_body: Option<String>,
}

/// Admin > Settings > Network > Outbound requests.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OutboundRequests {
    /// Hosts (`name`, `*.name`), addresses and CIDR ranges, optionally with `:port`, that
    /// webhooks may reach although they are local or private. At most 1000 entries.
    pub outbound_local_requests_allowlist: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchProject {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub path_with_namespace: String,
    pub description: String,
    pub visibility: String,
    pub default_branch: String,
    pub archived: bool,
    pub web_url: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchAuthor {
    pub id: i64,
    pub username: String,
    pub name: String,
    #[serde(default)]
    pub avatar_path: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchIssue {
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
    pub project_path: String,
    pub title: String,
    pub state: String,
    pub confidential: bool,
    pub author: SearchAuthor,
    pub created_at: String,
    pub updated_at: String,
    pub web_url: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchMergeRequest {
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
    pub project_path: String,
    pub title: String,
    pub state: String,
    pub draft: bool,
    pub source_branch: String,
    pub target_branch: String,
    pub author: SearchAuthor,
    pub created_at: String,
    pub updated_at: String,
    pub web_url: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchUser {
    pub id: i64,
    pub username: String,
    pub name: String,
    pub avatar_path: Option<String>,
    pub web_url: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchLine {
    /// 1-based line number.
    pub number: u32,
    pub text: String,
    /// Matches as `[start, end)` UTF-16 offsets into `text`.
    pub highlights: Vec<[u32; 2]>,
}

/// A file of a project's default branch.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchBlob {
    pub project_id: i64,
    pub project_path: String,
    pub path: String,
    pub filename: String,
    #[serde(rename = "ref")]
    #[schema(rename = "ref")]
    pub ref_name: String,
    pub blob_id: String,
    /// The first line number of the snippet.
    pub startline: u32,
    pub lines: Vec<SearchLine>,
    pub web_url: String,
}

/// One page of results; only the list of the requested scope is filled.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchResults {
    /// `projects`, `issues`, `merge_requests`, `users` or `blobs`
    pub scope: String,
    pub projects: Vec<SearchProject>,
    pub issues: Vec<SearchIssue>,
    pub merge_requests: Vec<SearchMergeRequest>,
    pub users: Vec<SearchUser>,
    pub blobs: Vec<SearchBlob>,
    pub page: i64,
    pub per_page: i64,
    /// Set when more results may follow.
    pub next_page: Option<i64>,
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

macro_rules! hook_endpoints {
    ($role:literal,
     $list:ident, $hooks_path:literal, $create:ident, $get:ident, $hook_path:literal,
     $update:ident, $delete:ident, $test:ident, $test_path:literal,
     $deliveries:ident, $deliveries_path:literal, $delivery:ident, $delivery_path:literal,
     $redeliver:ident, $redeliver_path:literal) => {
        endpoint!(
            $list,
            get,
            $hooks_path,
            params(
                ("id" = String, Path),
                ("after" = Option<i64>, Query, description = "Hooks with a larger id (keyset)"),
                ("per_page" = Option<i64>, Query)
            ),
            responses(
                (status = 200, body = Vec<Hook>),
                (status = 403, description = $role),
                (status = 404, description = "Not found")
            )
        );
        endpoint!(
            $create,
            post,
            $hooks_path,
            params(("id" = String, Path)),
            request_body = CreateHook,
            responses(
                (status = 201, body = Hook),
                (status = 400, description = "Invalid input, or the URL is not allowed"),
                (status = 403, description = $role),
                (status = 404, description = "Not found"),
                (status = 409, description = "Archived project, or 100 hooks already")
            )
        );
        endpoint!(
            $get,
            get,
            $hook_path,
            params(("id" = String, Path), ("hook_id" = i64, Path)),
            responses(
                (status = 200, body = Hook),
                (status = 403, description = $role),
                (status = 404, description = "Not found")
            )
        );
        endpoint!(
            $update,
            patch,
            $hook_path,
            params(("id" = String, Path), ("hook_id" = i64, Path)),
            request_body = UpdateHook,
            responses(
                (status = 200, body = Hook),
                (status = 400, description = "Invalid input, or the URL is not allowed"),
                (status = 403, description = $role),
                (status = 404, description = "Not found"),
                (status = 409, description = "Archived project")
            )
        );
        endpoint!(
            $delete,
            delete,
            $hook_path,
            params(("id" = String, Path), ("hook_id" = i64, Path)),
            responses(
                (status = 204),
                (status = 403, description = $role),
                (status = 404, description = "Not found"),
                (status = 409, description = "Archived project")
            )
        );
        endpoint!(
            $test,
            post,
            $test_path,
            params(
                ("id" = String, Path),
                ("hook_id" = i64, Path),
                ("trigger" = String, Path, description = "An event field, e.g. `push_events`")
            ),
            responses(
                (status = 201, body = HookDelivery, description = "Queued; poll the delivery"),
                (status = 400, description = "Unknown event, or nothing to send for it"),
                (status = 403, description = $role),
                (status = 404, description = "Not found"),
                (status = 429, description = "Rate limited")
            )
        );
        endpoint!(
            $deliveries,
            get,
            $deliveries_path,
            params(
                ("id" = String, Path),
                ("hook_id" = i64, Path),
                ("before" = Option<i64>, Query, description = "Deliveries with a smaller id (keyset)"),
                ("per_page" = Option<i64>, Query)
            ),
            responses(
                (status = 200, body = Vec<HookDelivery>),
                (status = 403, description = $role),
                (status = 404, description = "Not found")
            )
        );
        endpoint!(
            $delivery,
            get,
            $delivery_path,
            params(("id" = String, Path), ("hook_id" = i64, Path), ("delivery_id" = i64, Path)),
            responses(
                (status = 200, body = HookDeliveryDetail),
                (status = 403, description = $role),
                (status = 404, description = "Not found")
            )
        );
        endpoint!(
            $redeliver,
            post,
            $redeliver_path,
            params(("id" = String, Path), ("hook_id" = i64, Path), ("delivery_id" = i64, Path)),
            responses(
                (status = 201, body = HookDelivery, description = "Queued with the same body and delivery id"),
                (status = 403, description = $role),
                (status = 404, description = "Not found"),
                (status = 409, description = "The delivery is still pending"),
                (status = 429, description = "Rate limited")
            )
        );
    };
}

hook_endpoints!(
    "Maintainer role required",
    project_hooks,
    "/api/v1/projects/{id}/hooks",
    create_project_hook,
    project_hook,
    "/api/v1/projects/{id}/hooks/{hook_id}",
    update_project_hook,
    delete_project_hook,
    test_project_hook,
    "/api/v1/projects/{id}/hooks/{hook_id}/test/{trigger}",
    project_hook_deliveries,
    "/api/v1/projects/{id}/hooks/{hook_id}/deliveries",
    project_hook_delivery,
    "/api/v1/projects/{id}/hooks/{hook_id}/deliveries/{delivery_id}",
    redeliver_project_hook,
    "/api/v1/projects/{id}/hooks/{hook_id}/deliveries/{delivery_id}/redeliver"
);
hook_endpoints!(
    "Owner role required",
    group_hooks,
    "/api/v1/groups/{id}/hooks",
    create_group_hook,
    group_hook,
    "/api/v1/groups/{id}/hooks/{hook_id}",
    update_group_hook,
    delete_group_hook,
    test_group_hook,
    "/api/v1/groups/{id}/hooks/{hook_id}/test/{trigger}",
    group_hook_deliveries,
    "/api/v1/groups/{id}/hooks/{hook_id}/deliveries",
    group_hook_delivery,
    "/api/v1/groups/{id}/hooks/{hook_id}/deliveries/{delivery_id}",
    redeliver_group_hook,
    "/api/v1/groups/{id}/hooks/{hook_id}/deliveries/{delivery_id}/redeliver"
);

endpoint!(
    outbound_requests,
    get,
    "/api/v1/admin/settings/outbound_requests",
    responses(
        (status = 200, body = OutboundRequests),
        (
            status = 403,
            description = "Administrator in sudo mode required"
        )
    )
);
endpoint!(
    update_outbound_requests,
    put,
    "/api/v1/admin/settings/outbound_requests",
    request_body = OutboundRequests,
    responses(
        (status = 200, body = OutboundRequests),
        (status = 400, description = "Invalid entry"),
        (
            status = 403,
            description = "Administrator in sudo mode required"
        )
    )
);

endpoint!(
    search,
    get,
    "/api/v1/search",
    params(
        ("scope" = String, Query, description = "`projects`, `issues`, `merge_requests`, `users` or `blobs` (`code` is an alias)"),
        ("search" = String, Query, description = "Words and `\"phrases\"`; for code also `filename:`, `path:`, `extension:`, `lang:` (prefix `-` to exclude). At most 256 characters and 32 terms; no wildcards."),
        ("project_id" = Option<String>, Query, description = "Search one project (id or full path)"),
        ("group_id" = Option<String>, Query, description = "Search a group and its subgroups (id or full path)"),
        ("page" = Option<i64>, Query, description = "1-based; at most 1000 results deep"),
        ("per_page" = Option<i64>, Query, description = "Default 20, at most 100")
    ),
    responses(
        (status = 200, body = SearchResults),
        (status = 400, description = "Invalid scope or search"),
        (status = 404, description = "Not signed in, or the project or group is not visible"),
        (status = 429, description = "Rate limited"),
        (status = 503, description = "Search is not available")
    )
);

#[derive(OpenApi)]
#[openapi(
    paths(
        project_hooks,
        create_project_hook,
        project_hook,
        update_project_hook,
        delete_project_hook,
        test_project_hook,
        project_hook_deliveries,
        project_hook_delivery,
        redeliver_project_hook,
        group_hooks,
        create_group_hook,
        group_hook,
        update_group_hook,
        delete_group_hook,
        test_group_hook,
        group_hook_deliveries,
        group_hook_delivery,
        redeliver_group_hook,
        outbound_requests,
        update_outbound_requests,
        search
    ),
    components(schemas(
        Hook,
        CreateHook,
        UpdateHook,
        HookDelivery,
        HookDeliveryDetail,
        OutboundRequests,
        SearchProject,
        SearchAuthor,
        SearchIssue,
        SearchMergeRequest,
        SearchUser,
        SearchLine,
        SearchBlob,
        SearchResults
    ))
)]
pub struct IntegrationsApi;

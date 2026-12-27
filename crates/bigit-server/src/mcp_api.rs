//! HTTP contract of the MCP server (INT-1): the endpoint AI clients use, and the tokens
//! users create for them.
use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, post, put},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct McpPermission {
    pub key: String,
    /// Heading the permission is listed under.
    pub group: String,
    pub label: String,
    /// Whether it allows changes.
    pub write: bool,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct McpAccess {
    /// Null includes all current and future projects. An empty list allows none.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub project_ids: Option<Vec<i64>>,
    /// Group tools only. Selecting a group does not select its projects or subgroups.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub group_ids: Option<Vec<i64>>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct McpToken {
    pub id: i64,
    pub name: String,
    pub token_prefix: String,
    pub access: McpAccess,
    pub permissions: Vec<String>,
    /// CIDR blocks the token works from.
    pub allowed_ips: Vec<String>,
    /// Null: the token never expires.
    pub expires_at: Option<String>,
    pub last_used_at: Option<String>,
    pub last_used_ip: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct McpSettings {
    /// The address AI clients connect to.
    pub url: String,
    /// The address this request came from.
    pub current_ip: String,
    /// Every permission a token can have.
    pub available_permissions: Vec<McpPermission>,
    pub tokens: Vec<McpToken>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateMcpToken {
    pub name: String,
    /// Omitted or null includes all projects and groups the owner can access.
    pub access: Option<McpAccess>,
    pub permissions: Vec<String>,
    /// IP addresses or CIDR blocks; at least one. IPv4 blocks are `/8` or smaller, IPv6
    /// blocks `/32` or smaller.
    pub allowed_ips: Vec<String>,
    /// RFC 3339, at most 365 days ahead. Omitted or null: the token never expires and
    /// works until it is revoked.
    #[serde(default)]
    pub expires_at: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateMcpToken {
    pub name: String,
    /// Omitted or null leaves both selections unchanged.
    pub access: Option<McpAccess>,
    pub permissions: Vec<String>,
    pub allowed_ips: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct IssuedMcpToken {
    /// Returned once.
    pub token: String,
    pub id: i64,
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
    mcp,
    post,
    "/api/v1/mcp",
    request_body = Object,
    responses(
        (
            status = 200,
            body = Object,
            description =
                "The JSON-RPC response (MCP Streamable HTTP, without sessions or streams)"
        ),
        (status = 202, description = "A notification was accepted"),
        (
            status = 400,
            description = "Not a single JSON-RPC message, or an unsupported protocol version"
        ),
        (
            status = 401,
            description = "Missing, unknown, expired or revoked MCP token"
        ),
        (
            status = 403,
            description = "The token may not be used from this address, or a foreign Origin"
        ),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    mcp_settings,
    get,
    "/api/v1/user/mcp",
    responses(
        (status = 200, body = McpSettings),
        (status = 401, description = "Session required")
    )
);
endpoint!(
    create_mcp_token,
    post,
    "/api/v1/user/mcp/tokens",
    request_body = CreateMcpToken,
    responses(
        (status = 200, body = IssuedMcpToken),
        (
            status = 400,
            description = "Invalid name, permission, address, selection or expiry"
        ),
        (status = 401, description = "Session required"),
        (status = 403, description = "Sudo mode required"),
        (status = 404, description = "Project or group not found"),
        (status = 409, description = "Too many tokens"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    update_mcp_token,
    put,
    "/api/v1/user/mcp/tokens/{id}",
    params(("id" = i64, Path)),
    request_body = UpdateMcpToken,
    responses(
        (
            status = 204,
            description = "Changed; applies to the next call"
        ),
        (
            status = 400,
            description = "Invalid name, permission, selection or address"
        ),
        (status = 401, description = "Session required"),
        (status = 403, description = "Sudo mode required"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    revoke_mcp_token,
    delete,
    "/api/v1/user/mcp/tokens/{id}",
    params(("id" = i64, Path)),
    responses(
        (status = 204, description = "Revoked"),
        (status = 401, description = "Session required"),
        (status = 403, description = "Sudo mode required"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);

#[derive(OpenApi)]
#[openapi(
    paths(
        mcp,
        mcp_settings,
        create_mcp_token,
        update_mcp_token,
        revoke_mcp_token
    ),
    components(schemas(
        McpPermission,
        McpAccess,
        McpToken,
        McpSettings,
        CreateMcpToken,
        UpdateMcpToken,
        IssuedMcpToken
    ))
)]
pub struct McpApi;

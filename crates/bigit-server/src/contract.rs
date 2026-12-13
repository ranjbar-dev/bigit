use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, post},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Login {
    pub login: String,
    pub password: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Code {
    pub code: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AcceptInvite {
    pub password: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub name: String,
    pub is_admin: bool,
    pub totp_enabled: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AuthState {
    pub mfa_required: bool,
    pub mfa_methods: Vec<String>,
    pub user: Option<User>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Csrf {
    pub token: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TotpSetup {
    pub otpauth_uri: String,
    pub qr_svg: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoveryCodes {
    pub recovery_codes: Vec<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Invite {
    pub username: String,
    pub email: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateGroup {
    pub name: String,
    pub path: String,
    pub parent_id: Option<i64>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub id: i64,
    pub namespace_id: i64,
    pub name: String,
    pub full_path: String,
    pub parent_id: Option<i64>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateProject {
    pub name: String,
    pub path: String,
    pub namespace_id: i64,
    pub visibility: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub id: i64,
    pub namespace_id: i64,
    pub name: String,
    pub full_path: String,
    pub visibility: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AddMember {
    pub user_id: i64,
    pub access_level: i16,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub user_id: i64,
    pub username: String,
    pub access_level: i16,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Reauthenticate {
    pub password: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub id: i64,
    pub user_agent: Option<String>,
    pub last_seen_at: String,
    pub expires_at: String,
    pub current: bool,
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
    login,
    post,
    "/api/v1/auth/login",
    request_body = Login,
    responses(
        (status = 200, body = AuthState),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    logout,
    post,
    "/api/v1/auth/logout",
    responses(
        (status = 204),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    csrf,
    get,
    "/api/v1/csrf",
    responses(
        (status = 200, body = Csrf),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    current_user,
    get,
    "/api/v1/user",
    responses(
        (status = 200, body = User),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    accept_invite,
    post,
    "/api/v1/auth/invitations/{token}/accept",
    params(("token" = String, Path)),
    request_body = AcceptInvite,
    responses(
        (status = 200, body = AuthState),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    invite,
    post,
    "/api/v1/admin/users",
    request_body = Invite,
    responses(
        (status = 200, body = User),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    totp_setup,
    post,
    "/api/v1/user/totp/setup",
    responses(
        (status = 200, body = TotpSetup),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    totp_enable,
    post,
    "/api/v1/user/totp/enable",
    request_body = Code,
    responses(
        (status = 200, body = RecoveryCodes),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    totp_verify,
    post,
    "/api/v1/auth/mfa/totp",
    request_body = Code,
    responses(
        (status = 200, body = AuthState),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    recovery_verify,
    post,
    "/api/v1/auth/mfa/recovery",
    request_body = Code,
    responses(
        (status = 200, body = AuthState),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    sudo,
    post,
    "/api/v1/auth/sudo",
    request_body = Reauthenticate,
    responses(
        (status = 204),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    sessions,
    get,
    "/api/v1/user/sessions",
    responses(
        (status = 200, body = [Session]),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    revoke_session,
    delete,
    "/api/v1/user/sessions/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 204),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    create_group,
    post,
    "/api/v1/groups",
    request_body = CreateGroup,
    responses(
        (status = 200, body = Group),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    group,
    get,
    "/api/v1/groups/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 200, body = Group),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    groups,
    get,
    "/api/v1/groups",
    responses(
        (status = 200, body = [Group]),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    create_project,
    post,
    "/api/v1/projects",
    request_body = CreateProject,
    responses(
        (status = 200, body = Project),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    project,
    get,
    "/api/v1/projects/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 200, body = Project),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    projects,
    get,
    "/api/v1/projects",
    responses(
        (status = 200, body = [Project]),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    add_group_member,
    post,
    "/api/v1/groups/{id}/members",
    params(("id" = String, Path)),
    request_body = AddMember,
    responses(
        (status = 200, body = Member),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    add_project_member,
    post,
    "/api/v1/projects/{id}/members",
    params(("id" = String, Path)),
    request_body = AddMember,
    responses(
        (status = 200, body = Member),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    group_members,
    get,
    "/api/v1/groups/{id}/members",
    params(("id" = String, Path)),
    responses(
        (status = 200, body = [Member]),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    project_members,
    get,
    "/api/v1/projects/{id}/members",
    params(("id" = String, Path)),
    responses(
        (status = 200, body = [Member]),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
#[derive(OpenApi)]
#[openapi(
    paths(
        login,
        logout,
        csrf,
        current_user,
        accept_invite,
        invite,
        totp_setup,
        totp_enable,
        totp_verify,
        recovery_verify,
        sudo,
        sessions,
        revoke_session,
        create_group,
        group,
        groups,
        create_project,
        project,
        projects,
        add_group_member,
        add_project_member,
        group_members,
        project_members
    ),
    components(schemas(
        Login,
        Code,
        AcceptInvite,
        User,
        AuthState,
        Csrf,
        TotpSetup,
        RecoveryCodes,
        Invite,
        CreateGroup,
        Group,
        CreateProject,
        Project,
        AddMember,
        Member,
        Reauthenticate,
        Session
    ))
)]
pub struct IdentityApi;

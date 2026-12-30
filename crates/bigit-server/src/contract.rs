use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, patch, post, put},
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
    pub avatar_path: Option<String>,
    pub theme: Option<String>,
    pub locale: Option<String>,
    pub impersonator_id: Option<i64>,
    /// Until when the session is re-authenticated (sudo mode). Absent when it is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sudo_expires_at: Option<String>,
    pub default_visibility: String,
    pub enrollment_required: bool,
    pub id: i64,
    pub username: String,
    pub email: String,
    pub name: String,
    pub is_admin: bool,
    pub totp_enabled: bool,
    /// The personal namespace: projects created with it are at `/<username>/<path>`.
    #[serde(default)]
    pub namespace_id: Option<i64>,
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

/// The first people with access to a project or group (direct and inherited, highest
/// role first) and how many there are in all. Only on project and group lists.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MembersPreview {
    pub count: i64,
    pub users: Vec<crate::planning::UserRef>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub require_2fa: bool,
    pub grace_days: i32,
    pub access_level: i16,
    pub id: i64,
    pub namespace_id: i64,
    pub name: String,
    pub full_path: String,
    pub parent_id: Option<i64>,
    /// Always present in responses.
    #[serde(default)]
    pub description: String,
    /// True when the caller has no role in the group (`access_level` 0) and sees it only
    /// because they are a direct member of a project or subgroup inside it: the overview,
    /// the subgroups and projects they can see, members, and the group's issues, merge
    /// requests, labels, milestones and boards, read-only. Settings, CI/CD, webhooks,
    /// registry and every change stay hidden. Always present in responses.
    #[serde(default)]
    pub limited: bool,
    /// The group's avatar (`/-/avatars/group/<id>?v=<version>`), or null without one.
    /// Always present in responses.
    #[serde(default)]
    pub avatar_path: Option<String>,
    /// Only on project and group lists: who has access, for the row's avatars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members: Option<MembersPreview>,
}

/// `PATCH /groups/{id}` (Owner). Name, path, description and visibility are group
/// settings; `require_2fa` and `grace_days` are the 2FA policy and also need sudo mode.
/// A new path keeps permanent redirects for the group, its subgroups and projects.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateGroup {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// `private` or `internal`: never more visible than the parent group, never less
    /// visible than a subgroup or project it contains.
    #[serde(default)]
    pub visibility: Option<String>,
    #[serde(default)]
    pub require_2fa: Option<bool>,
    /// 0 to 30.
    #[serde(default)]
    pub grace_days: Option<i32>,
}

/// `PUT /projects/{id}/avatar` and `PUT /groups/{id}/avatar`: exactly one image, with the
/// limits of `UpdateProfile` (the server decodes it and stores a re-encoded copy).
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SetAvatar {
    /// Base64 PNG still: at most 512 KiB and 512 px per side, not animated.
    #[serde(default)]
    pub avatar_png: Option<String>,
    /// Base64 GIF, may be animated: at most 2 MiB (413 above), 512 px per side, 120 frames
    /// and 60 s per loop. A single frame is stored as a PNG.
    #[serde(default)]
    pub avatar_gif: Option<String>,
}

/// `DELETE /groups/{id}`: the group's full path, typed to confirm.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteGroup {
    pub confirm: String,
}

/// `POST /groups/{id}/transfer`: the new parent group, or top level when omitted.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TransferGroup {
    #[serde(default)]
    pub group_id: Option<i64>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateProject {
    pub initialize_with_readme: Option<bool>,
    pub gitignore: Option<String>,
    pub license: Option<String>,
    pub name: String,
    pub path: String,
    pub namespace_id: i64,
    pub visibility: String,
    /// Import the repository from this public `https://` URL (no credentials; use
    /// `POST /api/v1/projects/import` for authenticated sources). Not combinable with the
    /// README, `.gitignore` or license options. The import runs in the background; see
    /// `GET /api/v1/projects/{id}/import`.
    #[serde(default)]
    pub import_url: Option<String>,
}

/// The newest pipeline of a project's default branch (AI task pipelines left out). Only on
/// project lists, and only for callers who can read the project's pipelines.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LastPipeline {
    pub id: i64,
    /// `created`, `pending`, `running`, `success`, `failed`, `canceled`, `skipped`,
    /// `manual` or `scheduled`
    pub status: String,
    /// Passed with allowed failures.
    pub warnings: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub default_branch: String,
    pub archived: bool,
    pub access_level: i16,
    pub id: i64,
    pub namespace_id: i64,
    pub name: String,
    pub full_path: String,
    pub visibility: String,
    /// The project description (plain text; empty when none). Always present in
    /// responses (optional in the schema only so older client fixtures stay valid).
    #[serde(default)]
    pub description: String,
    /// `merge` (merge commit), `squash` (every merge squashes into one commit on the
    /// target, no merge commit) or `ff` (fast-forward only).
    pub merge_method: String,
    /// `never`, `always`, `default_on` or `default_off`.
    pub squash_option: String,
    /// Merging is blocked while a resolvable thread is unresolved.
    pub only_allow_merge_if_all_discussions_are_resolved: bool,
    /// A push to the source branch removes the merge request's approvals.
    pub reset_approvals_on_push: bool,
    /// "Delete source branch" is preselected on new merge requests.
    pub remove_source_branch_after_merge: bool,
    /// "Pipelines must succeed": the merge check `ci_must_pass` requires the newest
    /// pipeline of the head commit to have succeeded. Always present in responses
    /// (optional in the schema only so older client fixtures stay valid).
    #[serde(default)]
    pub only_allow_merge_if_pipeline_succeeds: bool,
    /// With "Pipelines must succeed", a skipped pipeline counts as successful. Always
    /// present in responses.
    #[serde(default)]
    pub allow_merge_on_skipped_pipeline: bool,
    /// The project wiki (pages, API and `<project>.wiki.git`) is available. Always present
    /// in responses.
    #[serde(default)]
    pub wiki_enabled: bool,
    /// Project snippets (API and snippet repositories) are available. Always present in
    /// responses.
    #[serde(default)]
    pub snippets_enabled: bool,
    /// Clone URL over HTTPS (`<external URL>/<full_path>.git`). Always present in
    /// responses.
    #[serde(default)]
    pub http_url_to_repo: Option<String>,
    /// Clone URL over SSH (`git@<host>:<full_path>.git`, or `ssh://git@<host>:<port>/…`
    /// on a non-standard port). Always present in responses.
    #[serde(default)]
    pub ssh_url_to_repo: Option<String>,
    /// The project's avatar (`/-/avatars/project/<id>?v=<version>`), or null without one.
    /// Always present in responses.
    #[serde(default)]
    pub avatar_path: Option<String>,
    /// Only on project and group lists: who has access, for the row's avatars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members: Option<MembersPreview>,
    /// Only on project lists: the newest pipeline of the default branch, for the row's
    /// status icon. Absent when there is none or the caller cannot read pipelines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pipeline: Option<LastPipeline>,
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
    pub name: String,
    pub avatar_path: Option<String>,
    /// A bot account (project/deploy token users appear in project member lists).
    #[serde(default)]
    pub is_bot: bool,
    pub access_level: i16,
}

/// The group an inherited role comes from.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct MemberSource {
    pub id: i64,
    pub name: String,
    pub full_path: String,
}

/// A person whose role on a project or group comes from one of its ancestor groups.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct InheritedMember {
    pub user_id: i64,
    pub username: String,
    pub name: String,
    pub avatar_path: Option<String>,
    /// The highest inherited role.
    pub access_level: i16,
    pub source: MemberSource,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Reauthenticate {
    /// The current password, exactly as typed: not trimmed or normalized (as at sign-in).
    pub password: String,
}

/// An RFC 9457 problem response (docs/API.md "Errors").
#[derive(Serialize, Deserialize, ToSchema)]
pub struct Problem {
    /// Always `about:blank`; `code` tells refusals apart.
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub status: u16,
    pub detail: String,
    pub errors: std::collections::BTreeMap<String, Vec<String>>,
    /// Why a signed-in session was refused, when that is safe to tell: `wrong_password`,
    /// `account_locked` and `rate_limited` (with `Retry-After`), `busy`, `session_expired`,
    /// `second_factor_required`, `csrf_failed`, `origin_mismatch`, `sudo_required`,
    /// `read_only_session` or `enrollment_required`. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub impersonator_id: Option<i64>,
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
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateProfile {
    pub name: Option<String>,
    pub theme: Option<String>,
    pub locale: Option<String>,
    /// Base64 PNG still: at most 512 KiB and 512 px per side, not animated.
    pub avatar_png: Option<String>,
    /// Base64 GIF, may be animated: at most 2 MiB (413 above), a canvas of at most 512 px
    /// per side, 120 frames, 64 × 512 × 512 frame pixels in total and 60 s per loop. Frame
    /// delays under 20 ms are raised to 20 ms. The server decodes every frame and writes a
    /// new GIF (and a PNG of the first frame); a single frame is stored as a PNG. At most one
    /// of `avatar_png`, `avatar_gif` and `remove_avatar`.
    pub avatar_gif: Option<String>,
    pub remove_avatar: Option<bool>,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EmailChange {
    pub email: String,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EmailConfirmation {
    pub token: String,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Notifications {
    pub level: String,
    pub source_type: Option<String>,
    pub source_id: Option<i64>,
}
endpoint!(
    update_profile,
    patch,
    "/api/v1/user",
    request_body = UpdateProfile,
    responses(
        (status = 200, body = User),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 413, description = "Avatar upload too large"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(avatar,get,"/-/avatars/{id}",params(("id"=i64,Path),("still"=Option<String>,Query,description="`1` (or `true`): the first frame of an animated avatar as PNG (the same PNG for a still one)")),responses((status=200,body=Vec<u8>,content_type="image/png"),(status=304,description="Not modified"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Forbidden"),(status=404,description="Not found"),(status=429,description="Rate limited")));
endpoint!(
    change_email,
    post,
    "/api/v1/user/email",
    request_body = EmailChange,
    responses(
        (status = 204, description = "Accepted"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    confirm_email,
    post,
    "/api/v1/user/email/confirm",
    request_body = EmailConfirmation,
    responses(
        (status = 204, description = "Accepted"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangePassword {
    pub current_password: String,
    pub new_password: String,
}
endpoint!(
    change_password,
    put,
    "/api/v1/user/password",
    request_body = ChangePassword,
    responses(
        (
            status = 204,
            description = "Changed; other sessions revoked and the session rotated"
        ),
        (
            status = 400,
            description = "New password rejected by the password policy"
        ),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Current password incorrect, read-only or enrollment session"
        ),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(notifications,get,"/api/v1/user/notification_settings",params(("source_type"=Option<String>,Query),("source_id"=Option<i64>,Query)),responses((status=200,body=Notifications),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Forbidden"),(status=404,description="Not found"),(status=429,description="Rate limited")));
endpoint!(
    set_notifications,
    put,
    "/api/v1/user/notification_settings",
    request_body = Notifications,
    responses(
        (status = 200, body = Notifications),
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
        (
            status = 409,
            description = "The username or email address is already in use"
        ),
        (status = 400, description = "Invalid input"),
        (
            status = 401,
            description =
                "`code`: `second_factor_required` (an administrator's sign-in is not complete)",
            body = Problem,
            content_type = "application/problem+json"
        ),
        (
            status = 403,
            description = "`code`: `sudo_required`, `csrf_failed`, `origin_mismatch`, `read_only_session` or `enrollment_required`",
            body = Problem,
            content_type = "application/problem+json"
        ),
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
    totp_disable,
    delete,
    "/api/v1/user/totp",
    responses(
        (
            status = 204,
            description = "Disabled; other sessions revoked and the session rotated"
        ),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Sudo mode required"),
        (status = 404, description = "TOTP is not enabled"),
        (
            status = 409,
            description = "2FA is enforced and no other second factor (passkey) remains"
        ),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    regenerate_recovery_codes,
    post,
    "/api/v1/user/totp/recovery_codes",
    responses(
        (
            status = 200,
            body = RecoveryCodes,
            description = "Ten new codes, shown once"
        ),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Sudo mode required"),
        (status = 404, description = "TOTP is not enabled"),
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
        (
            status = 204,
            description = "Sudo mode for 10 minutes; the session and CSRF cookies are rotated"
        ),
        (status = 400, description = "Invalid input"),
        (
            status = 401,
            description = "`code`: `wrong_password`, `session_expired` or `second_factor_required`",
            body = Problem,
            content_type = "application/problem+json"
        ),
        (
            status = 403,
            description = "`code`: `csrf_failed`, `origin_mismatch` or `read_only_session`",
            body = Problem,
            content_type = "application/problem+json"
        ),
        (status = 404, description = "Not found"),
        (
            status = 429,
            description =
                "`code`: `rate_limited` or `account_locked` (with `Retry-After`), or `busy`",
            body = Problem,
            content_type = "application/problem+json"
        )
    )
);
endpoint!(
    sessions,
    get,
    "/api/v1/user/sessions",
    params(("cursor"=Option<i64>,Query), ("per_page"=Option<i64>,Query, minimum=1, maximum=100)), responses(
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
    params(("cursor"=Option<i64>,Query), ("per_page"=Option<i64>,Query, minimum=1, maximum=100)), responses(
        (status = 200, body = [Group]),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    group_projects,
    get,
    "/api/v1/groups/{id}/projects",
    params(
        ("id" = String, Path, description = "Group ID or URL-encoded full path"),
        ("search" = Option<String>, Query, description = "Case-insensitive substring of the project name or path (1-255 characters)"),
        ("include_subgroups" = Option<bool>, Query, description = "Also list the projects of every subgroup (default false)"),
        ("order_by" = Option<String>, Query, description = "name or created_at (default)"),
        ("sort" = Option<String>, Query, description = "asc or desc; default asc for name, desc for created_at"),
        ("cursor" = Option<i64>, Query, description = "X-Next-Cursor of the previous page (a project ID)"),
        ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)
    ),
    responses(
        (status = 200, body = [Project], description = "Projects of the group the caller can see; X-Next-Cursor and Link when more follow"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    group_subgroups,
    get,
    "/api/v1/groups/{id}/subgroups",
    params(
        ("id" = String, Path, description = "Group ID or URL-encoded full path"),
        ("search" = Option<String>, Query, description = "Case-insensitive substring of the subgroup name or path (1-255 characters)"),
        ("cursor" = Option<i64>, Query, description = "X-Next-Cursor of the previous page (a group ID)"),
        ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)
    ),
    responses(
        (status = 200, body = [Group], description = "Direct subgroups the caller can see, by name; X-Next-Cursor and Link when more follow"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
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
    params(
        ("personal"=Option<bool>,Query,description="Only projects in the caller's own namespace"),
        ("membership"=Option<bool>,Query,description="Only projects the caller has a role on"),
        ("archived"=Option<bool>,Query,description="Only archived projects, or only others"),
        ("search"=Option<String>,Query,description="Part of the name or path (1-255 characters)"),
        ("cursor"=Option<i64>,Query), ("per_page"=Option<i64>,Query, minimum=1, maximum=100)), responses(
        (status = 200, body = [Project]),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
/// Projects per tab of the project list.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct ProjectCounts {
    /// Every project the caller can read, archived ones included.
    pub all: i64,
    /// Active projects in the caller's own namespace.
    pub personal: i64,
    /// Active projects the caller has a role on.
    pub member: i64,
    /// Archived projects the caller has a role on.
    pub inactive: i64,
}
endpoint!(
    project_counts,
    get,
    "/api/v1/projects/counts",
    responses(
        (status = 200, body = ProjectCounts),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not signed in")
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
    params(("id" = String, Path),("cursor"=Option<i64>,Query), ("per_page"=Option<i64>,Query, minimum=1, maximum=100)),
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
    params(("id" = String, Path),("cursor"=Option<i64>,Query), ("per_page"=Option<i64>,Query, minimum=1, maximum=100)),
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
    group_inherited_members,
    get,
    "/api/v1/groups/{id}/members/inherited",
    params(("id" = String, Path),("cursor"=Option<i64>,Query), ("per_page"=Option<i64>,Query, minimum=1, maximum=100)),
    responses(
        (status = 200, body = [InheritedMember]),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    project_inherited_members,
    get,
    "/api/v1/projects/{id}/members/inherited",
    params(("id" = String, Path),("cursor"=Option<i64>,Query), ("per_page"=Option<i64>,Query, minimum=1, maximum=100)),
    responses(
        (status = 200, body = [InheritedMember]),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Not found")
    )
);
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AddSshKey {
    pub title: String,
    pub public_key: String,
    pub expires_at: Option<String>,
}
#[derive(Serialize, Deserialize, ToSchema)]
pub struct SshKey {
    pub id: i64,
    pub title: String,
    pub key_type: String,
    pub public_key: String,
    pub fingerprint_sha256: String,
    pub expires_at: Option<String>,
}
/// A deploy key (AUTH-8): an SSH key that can clone (and, with `can_push`, push to
/// unprotected branches of) one project over SSH. It never works for the API or the web.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AddDeployKey {
    pub title: String,
    pub key: String,
    /// Write access: push to branches and tags that no protected-ref rule matches.
    #[serde(default)]
    pub can_push: bool,
    /// RFC 3339; omitted for a key that never expires.
    #[serde(default)]
    pub expires_at: Option<String>,
}
#[derive(Serialize, Deserialize, ToSchema)]
pub struct DeployKey {
    pub id: i64,
    pub title: String,
    pub key_type: String,
    pub key: String,
    pub fingerprint_sha256: String,
    pub can_push: bool,
    pub expires_at: Option<String>,
    pub last_used_at: Option<String>,
    pub created_at: String,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AddGpgKey {
    pub public_key: String,
}
#[derive(Serialize, Deserialize, ToSchema)]
pub struct GpgKey {
    pub id: i64,
    pub key_id: String,
    pub fingerprint: String,
    pub public_key: String,
    pub emails: Vec<String>,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateToken {
    pub name: String,
    pub scopes: Vec<String>,
    pub expires_at: String,
}
#[derive(Serialize, Deserialize, ToSchema)]
pub struct TokenInfo {
    pub id: i64,
    pub name: String,
    pub scopes: Vec<String>,
    pub token_prefix: String,
    pub expires_at: String,
    pub last_used_at: Option<String>,
}
#[derive(Serialize, Deserialize, ToSchema)]
pub struct IssuedToken {
    pub token: String,
    pub info: TokenInfo,
}
endpoint!(ssh_keys,get,"/api/v1/user/ssh_keys",params(("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[SshKey]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Forbidden"),(status=404,description="Not found"),(status=409,description="Conflict"),(status=429,description="Rate limited")));
endpoint!(
    create_ssh_keys,
    post,
    "/api/v1/user/ssh_keys",
    request_body = AddSshKey,
    responses(
        (status = 200, body = SshKey),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    delete_ssh_keys,
    delete,
    "/api/v1/user/ssh_keys/{id}",
    params(("id" = i64, Path)),
    responses(
        (status = 204),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    deploy_keys,
    get,
    "/api/v1/projects/{id}/deploy_keys",
    params(
        ("id" = i64, Path),
        ("cursor" = Option<i64>, Query),
        ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)
    ),
    responses(
        (status = 200, body = [DeployKey], description = "Maintainer+; `X-Next-Cursor` when more"),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    create_deploy_key,
    post,
    "/api/v1/projects/{id}/deploy_keys",
    params(("id" = i64, Path)),
    request_body = AddDeployKey,
    responses(
        (
            status = 200,
            body = DeployKey,
            description = "Maintainer+ in sudo mode; audited"
        ),
        (status = 400, description = "Invalid input"),
        (
            status = 403,
            description = "Forbidden or sudo mode required"
        ),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Archived project, or the key is already a user key or deploy key"
        ),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    delete_deploy_key,
    delete,
    "/api/v1/projects/{id}/deploy_keys/{key_id}",
    params(("id" = i64, Path), ("key_id" = i64, Path)),
    responses(
        (
            status = 204,
            description = "Maintainer+ in sudo mode; audited"
        ),
        (
            status = 403,
            description = "Forbidden or sudo mode required"
        ),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(gpg_keys,get,"/api/v1/user/gpg_keys",params(("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[GpgKey]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Forbidden"),(status=404,description="Not found"),(status=409,description="Conflict"),(status=429,description="Rate limited")));
endpoint!(
    create_gpg_keys,
    post,
    "/api/v1/user/gpg_keys",
    request_body = AddGpgKey,
    responses(
        (status = 200, body = GpgKey),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    delete_gpg_keys,
    delete,
    "/api/v1/user/gpg_keys/{id}",
    params(("id" = i64, Path)),
    responses(
        (status = 204),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(tokens,get,"/api/v1/user/tokens",params(("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[TokenInfo]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Forbidden"),(status=404,description="Not found"),(status=409,description="Conflict"),(status=429,description="Rate limited")));
endpoint!(
    create_tokens,
    post,
    "/api/v1/user/tokens",
    request_body = CreateToken,
    responses(
        (status = 200, body = IssuedToken),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    delete_tokens,
    delete,
    "/api/v1/user/tokens/{id}",
    params(("id" = i64, Path)),
    responses(
        (status = 204),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict"),
        (status = 429, description = "Rate limited")
    )
);
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ForgotPassword {
    pub email: String,
}
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ResetPassword {
    pub token: String,
    pub password: String,
}
endpoint!(
    forgot_password,
    post,
    "/api/v1/auth/password/forgot",
    request_body = ForgotPassword,
    responses(
        (status = 204),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Forbidden"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    reset_password,
    post,
    "/api/v1/auth/password/reset",
    request_body = ResetPassword,
    responses(
        (status = 204),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Invalid reset"),
        (status = 429, description = "Rate limited")
    )
);
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WebauthnChallenge {
    pub public_key: serde_json::Value,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegisterPasskey {
    pub name: String,
    pub credential: serde_json::Value,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LoginPasskey {
    pub credential: serde_json::Value,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Passkey {
    pub id: i64,
    pub name: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AdminUser {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub name: String,
    pub is_admin: bool,
    /// `active`, `blocked` or `pending` (invited, not yet accepted).
    pub state: String,
    pub totp_enabled: bool,
    /// An authenticator app (TOTP) or at least one passkey.
    pub two_factor_enabled: bool,
    /// Deploy key and token bots, `bigit-bot` and the Ghost User.
    pub is_bot: bool,
    pub avatar_path: Option<String>,
    pub created_at: String,
    pub last_sign_in_at: Option<String>,
}
/// A direct membership on the admin user page.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AdminMembership {
    /// `group` or `project`.
    pub source_type: String,
    pub source_id: i64,
    pub full_path: String,
    pub name: String,
    /// 10 Guest, 20 Reporter, 30 Developer, 40 Maintainer, 50 Owner.
    pub access_level: i16,
    pub expires_at: Option<String>,
}
/// Something that must change before the user can be deleted: a group the user is the
/// only active Owner of (directly or inherited), or a project in the personal namespace.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AdminDeletionBlocker {
    /// `group` or `project`.
    pub kind: String,
    pub id: i64,
    pub full_path: String,
}
/// `GET /admin/users/{id}`: counts only, never credential values.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AdminUserDetail {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub name: String,
    pub is_admin: bool,
    pub state: String,
    pub is_bot: bool,
    /// The Ghost User that keeps deleted users' contributions.
    pub is_ghost: bool,
    pub avatar_path: Option<String>,
    pub created_at: String,
    pub last_sign_in_at: Option<String>,
    /// Last request of one of the user's own sessions (impersonation excluded).
    pub last_activity_at: Option<String>,
    pub totp_enabled: bool,
    pub passkeys: i64,
    pub ssh_keys: i64,
    pub gpg_keys: i64,
    /// Active (not revoked, not expired) personal access tokens.
    pub personal_access_tokens: i64,
    /// Pending accounts: when the latest invitation link expires.
    pub invitation_expires_at: Option<String>,
    /// Direct memberships by path, at most 100.
    pub memberships: Vec<AdminMembership>,
    /// More than 100 memberships exist.
    pub memberships_truncated: bool,
    /// Empty when the user can be deleted (at most 100).
    pub deletion_blockers: Vec<AdminDeletionBlocker>,
}
/// `PATCH /admin/users/{id}`: absent fields are kept.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AdminUpdateUser {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    /// Set by an administrator, the address counts as confirmed.
    #[serde(default)]
    pub email: Option<String>,
    /// Access level: `false` Regular, `true` Administrator.
    #[serde(default)]
    pub is_admin: Option<bool>,
}
/// `DELETE /admin/users/{id}`: the username, typed to confirm.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AdminDeleteUser {
    pub confirm: String,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub require_2fa: bool,
    pub grace_days: i32,
    pub default_visibility: String,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupSecurity {
    pub require_2fa: bool,
    pub grace_days: i32,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AuditEvent {
    pub id: i64,
    pub occurred_at: String,
    pub actor_id: Option<i64>,
    /// The acting account, when it still exists.
    #[serde(default)]
    pub actor: Option<crate::planning::UserRef>,
    pub action: String,
    pub entity_type: String,
    pub entity_id: Option<i64>,
    pub details: serde_json::Value,
    pub prev_hash: String,
    pub row_hash: String,
}
endpoint!(
    register_start,
    post,
    "/api/v1/user/webauthn/register/start",
    responses(
        (status = 200, body = WebauthnChallenge),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    register_finish,
    post,
    "/api/v1/user/webauthn/register/finish",
    request_body = RegisterPasskey,
    responses(
        (status = 200, body = Passkey),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    webauthn_login_start,
    post,
    "/api/v1/auth/webauthn/login/start",
    responses(
        (status = 200, body = WebauthnChallenge),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    webauthn_login_finish,
    post,
    "/api/v1/auth/webauthn/login/finish",
    request_body = LoginPasskey,
    responses(
        (status = 200, body = AuthState),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(passkeys,get,"/api/v1/user/webauthn",params(("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100)),responses((status=200,body=[Passkey]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Forbidden"),(status=404,description="Not found"),(status=429,description="Rate limited")));
endpoint!(
    delete_passkey,
    delete,
    "/api/v1/user/webauthn/{id}",
    params(("id" = i64, Path)),
    responses(
        (status = 204),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "2FA is enforced and this is the last second factor"
        ),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    admin_users,
    get,
    "/api/v1/admin/users",
    params(
        ("search" = Option<String>, Query, description = "Prefix of the username, name or email address (1-64 characters)"),
        ("username" = Option<String>, Query, description = "Exact username"),
        ("state" = Option<String>, Query, description = "active, blocked or pending"),
        ("admins" = Option<bool>, Query, description = "Administrators only"),
        ("two_factor" = Option<String>, Query, description = "enabled or disabled"),
        ("bots" = Option<bool>, Query, description = "Bot accounts instead of people"),
        ("order_by" = Option<String>, Query, description = "id (creation order; the only keyset order)"),
        ("sort" = Option<String>, Query, description = "desc (default, newest first) or asc"),
        ("cursor" = Option<i64>, Query),
        ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)
    ),
    responses(
        (status = 200, body = [AdminUser]),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    admin_user,
    get,
    "/api/v1/admin/users/{id}",
    params(("id" = i64, Path)),
    responses(
        (status = 200, body = AdminUserDetail),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    update_admin_user,
    patch,
    "/api/v1/admin/users/{id}",
    params(("id" = i64, Path)),
    request_body = AdminUpdateUser,
    responses(
        (status = 200, body = AdminUserDetail),
        (
            status = 400,
            description = "Invalid input or nothing to change"
        ),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Own access level, last administrator, bot account, username or email taken, or a personal namespace with projects"
        ),
        (
            status = 422,
            description = "Unknown field or malformed body"
        ),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    delete_admin_user,
    delete,
    "/api/v1/admin/users/{id}",
    params(("id" = i64, Path)),
    request_body = AdminDeleteUser,
    responses(
        (
            status = 204,
            description = "Deleted; contributions now belong to the Ghost User"
        ),
        (
            status = 400,
            description = "The confirmation does not match the username"
        ),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Yourself, the last administrator, a bot account, or the only Owner of a group (see deletion_blockers)"
        ),
        (
            status = 422,
            description = "Unknown field or malformed body"
        ),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    resend_invite,
    post,
    "/api/v1/admin/users/{id}/resend_invite",
    params(("id" = i64, Path)),
    responses(
        (
            status = 204,
            description = "A new invitation was queued; earlier links stop working"
        ),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found or not pending"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    block_user,
    post,
    "/api/v1/admin/users/{id}/block",
    params(("id" = i64, Path)),
    responses(
        (status = 204),
        (status = 400, description = "Yourself"),
        (status = 409, description = "The last active administrator"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    unblock_user,
    post,
    "/api/v1/admin/users/{id}/unblock",
    params(("id" = i64, Path)),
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
    reset_2fa,
    post,
    "/api/v1/admin/users/{id}/reset_2fa",
    params(("id" = i64, Path)),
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
    settings,
    get,
    "/api/v1/admin/settings",
    responses(
        (status = 200, body = Settings),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    save_settings,
    put,
    "/api/v1/admin/settings",
    request_body = Settings,
    responses(
        (status = 200, body = Settings),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
/// The last `audit_chain_verify` run (SECURITY.md §9).
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AuditChainHealth {
    /// `ok`, `broken`, or `unknown` when no verification has run yet.
    pub status: String,
    /// When the last verification ran (RFC 3339, UTC).
    pub checked_at: Option<String>,
    /// Events checked by the last verification.
    pub events_checked: i64,
    /// Events whose hash or link does not verify.
    pub broken_events: i64,
    /// The first event that does not verify.
    pub first_broken_id: Option<i64>,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AdminHealth {
    pub audit_chain: AuditChainHealth,
}
endpoint!(
    admin_health,
    get,
    "/api/v1/admin/health",
    responses(
        (status = 200, body = AdminHealth),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(audit_events,get,"/api/v1/admin/audit_events",params(("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query,minimum=1,maximum=100),("actor"=Option<i64>,Query),("action"=Option<String>,Query),("from"=Option<String>,Query),("to"=Option<String>,Query),("format"=Option<String>,Query)),responses((status=200,body=[AuditEvent]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Forbidden"),(status=404,description="Not found"),(status=429,description="Rate limited")));
endpoint!(
    group_security,
    patch,
    "/api/v1/groups/{id}",
    params(("id" = i64, Path)),
    request_body = UpdateGroup,
    responses(
        (
            status = 200,
            body = Group,
            description =
                "Owner; the 2FA fields also need sudo mode. Audited (group.update, group.security)"
        ),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "Path taken, or a visibility conflict with the parent or the contents"
        ),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    delete_group,
    delete,
    "/api/v1/groups/{id}",
    params(("id" = i64, Path)),
    request_body = DeleteGroup,
    responses(
        (
            status = 204,
            description = "Soft-deleted with its subgroups and projects; restorable for 7 days"
        ),
        (
            status = 400,
            description = "The confirmation is not the group's full path"
        ),
        (status = 403, description = "Owner in sudo mode required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    restore_group,
    post,
    "/api/v1/groups/{id}/restore",
    params(("id" = i64, Path)),
    responses(
        (
            status = 200,
            body = Group,
            description = "Owner, within 7 days of deletion"
        ),
        (
            status = 404,
            description = "Not found or no longer restorable"
        ),
        (
            status = 409,
            description = "The parent group is deleted, or the path is taken"
        )
    )
);
endpoint!(
    transfer_group,
    post,
    "/api/v1/groups/{id}/transfer",
    params(("id" = i64, Path)),
    request_body = TransferGroup,
    responses(
        (
            status = 200,
            body = Group,
            description =
                "Owner of the group and of the new parent; redirects keep old paths working"
        ),
        (status = 403, description = "Not an Owner of the new parent"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description =
                "Same parent, own subgroup, depth over 10, path taken, or a visibility conflict"
        )
    )
);
#[derive(OpenApi)]
#[openapi(
    paths(
        register_start,
        register_finish,
        webauthn_login_start,
        webauthn_login_finish,
        passkeys,
        delete_passkey,
        impersonate,
        access_tokens,
        create_access_token,
        revoke_access_token,
        deploy_tokens,
        create_deploy_token,
        revoke_deploy_token,
        admin_users,
        admin_user,
        update_admin_user,
        delete_admin_user,
        resend_invite,
        block_user,
        unblock_user,
        reset_2fa,
        settings,
        save_settings,
        audit_events,
        admin_health,
        group_security,
        delete_group,
        restore_group,
        transfer_group,
        forgot_password,
        reset_password,
        ssh_keys,
        create_ssh_keys,
        delete_ssh_keys,
        deploy_keys,
        create_deploy_key,
        delete_deploy_key,
        gpg_keys,
        create_gpg_keys,
        delete_gpg_keys,
        tokens,
        create_tokens,
        delete_tokens,
        login,
        logout,
        csrf,
        current_user,
        update_profile,
        avatar,
        change_email,
        confirm_email,
        change_password,
        notifications,
        set_notifications,
        accept_invite,
        invite,
        totp_setup,
        totp_enable,
        totp_disable,
        regenerate_recovery_codes,
        totp_verify,
        recovery_verify,
        sudo,
        sessions,
        revoke_session,
        create_group,
        group,
        groups,
        group_projects,
        group_subgroups,
        create_project,
        project,
        projects,
        add_group_member,
        add_project_member,
        group_members,
        group_inherited_members,
        project_inherited_members,
        project_counts,
        update_project,
        set_project_avatar,
        remove_project_avatar,
        project_avatar,
        set_group_avatar,
        remove_group_avatar,
        group_avatar,
        delete_project,
        restore_project,
        archive_project,
        unarchive_project,
        transfer_project,
        update_group_member,
        remove_group_member,
        update_project_member,
        remove_project_member,
        project_members
    ),
    components(schemas(
        LastPipeline,
        MembersPreview,
        SetAvatar,
        WebauthnChallenge,
        RegisterPasskey,
        LoginPasskey,
        Passkey,
        AdminUser,
        AdminUserDetail,
        AdminMembership,
        AdminDeletionBlocker,
        AdminUpdateUser,
        AdminDeleteUser,
        Settings,
        GroupSecurity,
        UpdateGroup,
        DeleteGroup,
        TransferGroup,
        AuditEvent,
        AuditChainHealth,
        AdminHealth,
        ForgotPassword,
        ResetPassword,
        AddSshKey,
        SshKey,
        AddGpgKey,
        GpgKey,
        AddDeployKey,
        DeployKey,
        CreateToken,
        TokenInfo,
        IssuedToken,
        Login,
        Code,
        AcceptInvite,
        User,
        UpdateProfile,
        EmailChange,
        EmailConfirmation,
        ChangePassword,
        Notifications,
        AuthState,
        Csrf,
        TotpSetup,
        RecoveryCodes,
        Invite,
        CreateGroup,
        Group,
        UpdateMember,
        UpdateProject,
        TransferProject,
        CreateProject,
        Project,
        AddMember,
        Member,
        Reauthenticate,
        Problem,
        Session
    ))
)]
pub struct IdentityApi;

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateProject {
    /// Owner only, as are `path` and `visibility`.
    pub name: Option<String>,
    pub path: Option<String>,
    pub visibility: Option<String>,
    /// Maintainer+, as are the other merge request settings: `merge`, `squash` or `ff`.
    pub merge_method: Option<String>,
    /// `never`, `always`, `default_on` or `default_off`.
    pub squash_option: Option<String>,
    pub only_allow_merge_if_all_discussions_are_resolved: Option<bool>,
    pub reset_approvals_on_push: Option<bool>,
    pub remove_source_branch_after_merge: Option<bool>,
    pub only_allow_merge_if_pipeline_succeeds: Option<bool>,
    pub allow_merge_on_skipped_pipeline: Option<bool>,
    /// Maintainer+, like the merge request settings: turn the project wiki on or off.
    #[serde(default)]
    pub wiki_enabled: Option<bool>,
    /// Maintainer+: turn project snippets on or off.
    #[serde(default)]
    pub snippets_enabled: Option<bool>,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TransferProject {
    pub namespace_id: i64,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateMember {
    pub access_level: i16,
}
endpoint!(
    update_project,
    patch,
    "/api/v1/projects/{id}",
    params(("id" = i64, Path)),
    request_body = UpdateProject,
    responses(
        (status = 200, body = Project),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict")
    )
);
endpoint!(
    set_project_avatar,
    put,
    "/api/v1/projects/{id}/avatar",
    params(("id" = i64, Path)),
    request_body = SetAvatar,
    responses(
        (status = 200, body = Project),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict"),
        (status = 413, description = "Avatar upload too large"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    remove_project_avatar,
    delete,
    "/api/v1/projects/{id}/avatar",
    params(("id" = i64, Path)),
    responses(
        (status = 200, body = Project),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict")
    )
);
endpoint!(project_avatar,get,"/-/avatars/project/{id}",params(("id"=i64,Path),("still"=Option<String>,Query,description="`1` (or `true`): the first frame of an animated avatar as PNG (the same PNG for a still one)")),responses((status=200,body=Vec<u8>,content_type="image/png"),(status=304,description="Not modified"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Forbidden"),(status=404,description="Not found")));
endpoint!(
    set_group_avatar,
    put,
    "/api/v1/groups/{id}/avatar",
    params(("id" = i64, Path)),
    request_body = SetAvatar,
    responses(
        (status = 200, body = Group),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict"),
        (status = 413, description = "Avatar upload too large"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    remove_group_avatar,
    delete,
    "/api/v1/groups/{id}/avatar",
    params(("id" = i64, Path)),
    responses(
        (status = 200, body = Group),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict")
    )
);
endpoint!(group_avatar,get,"/-/avatars/group/{id}",params(("id"=i64,Path),("still"=Option<String>,Query,description="`1` (or `true`): the first frame of an animated avatar as PNG (the same PNG for a still one)")),responses((status=200,body=Vec<u8>,content_type="image/png"),(status=304,description="Not modified"),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Forbidden"),(status=404,description="Not found")));
endpoint!(
    delete_project,
    delete,
    "/api/v1/projects/{id}",
    params(("id" = i64, Path)),
    responses(
        (status = 204, description = "Removed"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict")
    )
);
endpoint!(
    restore_project,
    post,
    "/api/v1/projects/{id}/restore",
    params(("id" = i64, Path)),
    responses(
        (status = 200, body = Project),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict")
    )
);
endpoint!(
    archive_project,
    post,
    "/api/v1/projects/{id}/archive",
    params(("id" = i64, Path)),
    responses(
        (status = 200, body = Project),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict")
    )
);
endpoint!(
    unarchive_project,
    post,
    "/api/v1/projects/{id}/unarchive",
    params(("id" = i64, Path)),
    responses(
        (status = 200, body = Project),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict")
    )
);
endpoint!(
    transfer_project,
    post,
    "/api/v1/projects/{id}/transfer",
    params(("id" = i64, Path)),
    request_body = TransferProject,
    responses(
        (status = 200, body = Project),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict")
    )
);
endpoint!(
    update_group_member,
    patch,
    "/api/v1/groups/{id}/members/{user_id}",
    params(("id" = i64, Path), ("user_id" = i64, Path)),
    request_body = UpdateMember,
    responses(
        (status = 200, body = Member),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict")
    )
);
endpoint!(
    remove_group_member,
    delete,
    "/api/v1/groups/{id}/members/{user_id}",
    params(("id" = i64, Path), ("user_id" = i64, Path)),
    responses(
        (status = 204, description = "Removed"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict")
    )
);
endpoint!(
    update_project_member,
    patch,
    "/api/v1/projects/{id}/members/{user_id}",
    params(("id" = i64, Path), ("user_id" = i64, Path)),
    request_body = UpdateMember,
    responses(
        (status = 200, body = Member),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict")
    )
);
endpoint!(
    remove_project_member,
    delete,
    "/api/v1/projects/{id}/members/{user_id}",
    params(("id" = i64, Path), ("user_id" = i64, Path)),
    responses(
        (status = 204, description = "Removed"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Conflict")
    )
);

endpoint!(
    impersonate,
    post,
    "/api/v1/admin/users/{id}/impersonate",
    params(("id" = i64, Path)),
    responses(
        (status = 204, description = "Read-only session started"),
        (status = 400, description = "Invalid target"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);

endpoint!(access_tokens,get,"/api/v1/projects/{id}/access_tokens",params(("id"=i64,Path),("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query)),responses((status=200,body=[TokenInfo]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Insufficient role"),(status=404,description="Not found"),(status=429,description="Rate limited")));
endpoint!(
    create_access_token,
    post,
    "/api/v1/projects/{id}/access_tokens",
    params(("id" = i64, Path)),
    request_body = CreateToken,
    responses(
        (status = 200, body = IssuedToken),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    revoke_access_token,
    delete,
    "/api/v1/projects/{id}/access_tokens/{token_id}",
    params(("id" = i64, Path), ("token_id" = i64, Path)),
    responses(
        (status = 204, description = "Revoked"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(deploy_tokens,get,"/api/v1/projects/{id}/deploy_tokens",params(("id"=i64,Path),("cursor"=Option<i64>,Query),("per_page"=Option<i64>,Query)),responses((status=200,body=[TokenInfo]),(status=400,description="Invalid input"),(status=401,description="Authentication required"),(status=403,description="Insufficient role"),(status=404,description="Not found"),(status=429,description="Rate limited")));
endpoint!(
    create_deploy_token,
    post,
    "/api/v1/projects/{id}/deploy_tokens",
    params(("id" = i64, Path)),
    request_body = CreateToken,
    responses(
        (status = 200, body = IssuedToken),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    revoke_deploy_token,
    delete,
    "/api/v1/projects/{id}/deploy_tokens/{token_id}",
    params(("id" = i64, Path), ("token_id" = i64, Path)),
    responses(
        (status = 204, description = "Revoked"),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Insufficient role"),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);

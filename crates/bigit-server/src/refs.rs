//! Shared authorization for the Git transport and the repository REST API.
use crate::namespaces::Authorized;
use axum::{
    Json, Router,
    extract::{OriginalUri, Path, Query},
    http::{HeaderMap, HeaderValue, StatusCode as Status},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use bigit_core::refs::{self as names, ZERO};
use bigit_crypto::{digest, verify_password};
use bigit_db::{PgPool, git as db, identity, namespaces};
use bigit_server::repository::{self as api, HookInput, HookResult, RefUpdate, RepositoryRef};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};

mod hooks;
pub(crate) mod storage;
#[cfg(test)]
pub(crate) use hooks::pre_receive;
#[cfg(any(unix, test))]
pub(crate) use hooks::pre_receive_as;
pub(crate) use hooks::{Policy, mirrored, post_receive};
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, Status>;
const BAD: Status = Status::BAD_REQUEST;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;
const HIDDEN: Status = Status::NOT_FOUND;
const DENIED: Status = Status::FORBIDDEN;

/// The agent job whose live AI job token `secret` is, when it pushes to `project_id`
/// (`None` for any other credential). The pre-receive check then allows bigit-bot only
/// that job's own branch.
pub(crate) async fn ai_job(pool: &PgPool, secret: &str, project_id: i64) -> Result<Option<i64>> {
    if !secret.starts_with("bgj_") {
        return Ok(None);
    }
    Ok(bigit_db::ai::job_for_token(pool, &digest(secret))
        .await
        .map_err(|_| ERROR)?
        .filter(|j| j.project_id == project_id && j.live)
        .map(|j| j.job_id))
}

pub(crate) async fn basic(
    pool: &PgPool,
    login: &str,
    password: SecretString,
    ip: &str,
    write: bool,
    project_id: i64,
) -> Result<i64> {
    let secret = password.expose_secret();
    if login.is_empty() || login.len() > 254 || secret.is_empty() || secret.len() > 512 {
        return Err(Status::UNAUTHORIZED);
    }
    let key = |identifier: &str| {
        format!(
            "{:x?}",
            digest(&format!("git|{ip}|{}", identifier.to_ascii_lowercase()))
        )
    };
    if secret.starts_with("bgt_")
        || secret.starts_with("bgp_")
        || secret.starts_with("bgd_")
        || secret.starts_with("bgj_")
    {
        let hash = digest(secret);
        let user = if secret.starts_with("bgt_") {
            bigit_db::tokens::resolve(pool, &hash)
                .await
                .map_err(|_| ERROR)?
                .filter(|p| {
                    p.scopes.iter().any(|s| {
                        matches!(s.as_str(), "api" | "write_repository")
                            || (!write && s == "read_repository")
                    })
                })
                .map(|p| p.user_id)
        } else if secret.starts_with("bgj_") && login != "gitlab-ci-token" {
            // CI job tokens never write (the resolver allows writes only for AI job
            // tokens with `write_repository`, which push the task's `ai/` branch).
            None
        } else {
            bigit_db::repository_tokens::resolve(pool, project_id, &hash, write)
                .await
                .map_err(|_| ERROR)?
        };
        if let Some(id) = user {
            return Ok(id);
        }
        if !identity::throttle(pool, &key("invalid-token"), identity::Limit::STRICT)
            .await
            .map_err(|_| ERROR)?
            .allowed
        {
            return Err(Status::TOO_MANY_REQUESTS);
        }
        return Err(Status::UNAUTHORIZED);
    }
    // Git sends the password with every request, about three per push: only failures may
    // use up the limit, so an accepted password returns its attempt below.
    let bucket = key(login);
    if !identity::throttle(pool, &bucket, identity::Limit::STRICT)
        .await
        .map_err(|_| ERROR)?
        .allowed
    {
        return Err(Status::TOO_MANY_REQUESTS);
    }
    let row = identity::credentials(pool, login)
        .await
        .map_err(|_| ERROR)?;
    let hash = row
        .as_ref()
        .and_then(|r| r.password_hash.as_deref())
        .map(SecretString::from);
    let check = verify_password(password, hash)
        .await
        .map_err(|_| Status::SERVICE_UNAVAILABLE)?;
    if let Some(r) = row.as_ref().filter(|r| r.active && check.valid) {
        if !r.totp_enabled
            && !r.has_passkey
            && db::password_allowed(
                pool,
                r.id,
                r.password_hash.as_deref().ok_or(Status::UNAUTHORIZED)?,
            )
            .await
            .map_err(|_| ERROR)?
        {
            identity::refund(pool, &bucket).await.map_err(|_| ERROR)?;
            return Ok(r.id);
        }
    } else {
        identity::failed(pool, row.map(|r| r.id))
            .await
            .map_err(|_| ERROR)?;
    }
    Err(Status::UNAUTHORIZED)
}

pub fn register(mut app: Router) -> Router {
    app = api::branches(app, list::<false>);
    app = api::tags(app, list::<true>);
    app = api::create_branch(app, create::<false>);
    app = api::create_tag(app, create::<true>);
    app = api::delete_branch(app, delete::<false>);
    app = api::delete_tag(app, delete::<true>);
    app = api::protected_refs(app, protections);
    app = api::protect(app, protect);
    app = api::change_protection(app, change);
    api::unprotect(app, unprotect)
}

#[derive(Deserialize)]
struct Page {
    cursor: Option<String>,
    per_page: Option<i64>,
}
impl Page {
    fn size(&self) -> Result<i64> {
        let n = self.per_page.unwrap_or(20);
        (1..=100).contains(&n).then_some(n).ok_or(BAD)
    }
    fn respond<T: Serialize>(
        &self,
        mut items: Vec<T>,
        uri: OriginalUri,
        cursor: impl FnOnce(&T) -> String,
    ) -> Result<Response> {
        let n = self.size()? as usize;
        let mut headers = HeaderMap::new();
        if items.len() > n {
            items.truncate(n);
            let next = cursor(items.last().ok_or(ERROR)?);
            headers.insert(
                "x-next-cursor",
                HeaderValue::from_str(&next).map_err(|_| ERROR)?,
            );
            headers.insert(
                "link",
                HeaderValue::from_str(&format!(
                    "<{}?per_page={n}&cursor={next}>; rel=\"next\"",
                    uri.0.path()
                ))
                .map_err(|_| BAD)?,
            );
        }
        Ok((headers, Json(items)).into_response())
    }
}

fn public(r: db::Rule) -> api::ProtectedRef {
    api::ProtectedRef {
        id: r.id,
        project_id: r.project_id,
        kind: r.kind,
        pattern: r.pattern,
        push_access_level: r.push_access_level,
        merge_access_level: r.merge_access_level,
        allow_force_push: r.allow_force_push,
        allow_delete: r.allow_delete,
        require_signed_commits: r.require_signed_commits,
        required_approvals: r.required_approvals,
        code_owner_approval: r.code_owner_approval,
    }
}
async fn protections(
    a: Authorized,
    Path(id): Path<String>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = a.repository(&id, 20).await?;
    let cursor = page
        .cursor
        .as_deref()
        .unwrap_or("0")
        .parse::<i64>()
        .map_err(|_| BAD)?;
    if cursor < 0 {
        return Err(BAD);
    }
    let rows = db::rules(&a.pool, p.id, cursor, Some(page.size()? + 1))
        .await
        .map_err(|_| ERROR)?;
    page.respond(rows.into_iter().map(public).collect(), uri, |r| {
        r.id.to_string()
    })
}

async fn save(
    a: Authorized,
    id: String,
    pid: Option<i64>,
    r: api::Protection,
) -> Result<Json<api::ProtectedRef>> {
    let p = a.repository(&id, 40).await?;
    if !matches!(r.kind.as_str(), "branch" | "tag")
        || !names::valid(&r.pattern, true)
        || !matches!(r.push_access_level, 0 | 30 | 40 | 50)
        || !matches!(r.merge_access_level, 0 | 30 | 40 | 50)
        || !(0..=100).contains(&r.required_approvals)
        // Code owners are not part of the PRD (REPO-5, MR-4); the flag stays in the
        // contract for compatibility but can only be false (DECISIONS.md).
        || r.code_owner_approval
    {
        return Err(BAD);
    }
    let mut row = db::Rule {
        id: 0,
        project_id: p.id,
        kind: r.kind,
        pattern: r.pattern,
        push_access_level: r.push_access_level,
        merge_access_level: r.merge_access_level,
        allow_force_push: r.allow_force_push,
        allow_delete: r.allow_delete,
        require_signed_commits: r.require_signed_commits,
        required_approvals: r.required_approvals,
        code_owner_approval: r.code_owner_approval,
    };
    row.id = db::change(&a.pool, a.viewer, p.id, pid, Some(row.clone()))
        .await
        .map_err(|e| {
            if namespaces::is_conflict(&e) {
                Status::CONFLICT
            } else {
                ERROR
            }
        })?
        .ok_or(HIDDEN)?;
    Ok(Json(public(row)))
}
async fn protect(
    a: Authorized,
    Path(id): Path<String>,
    Json(r): Json<api::Protection>,
) -> Result<Json<api::ProtectedRef>> {
    save(a, id, None, r).await
}
async fn change(
    a: Authorized,
    Path((id, pid)): Path<(String, i64)>,
    Json(r): Json<api::Protection>,
) -> Result<Json<api::ProtectedRef>> {
    save(a, id, Some(pid), r).await
}
async fn unprotect(a: Authorized, Path((id, pid)): Path<(String, i64)>) -> Result<Status> {
    let p = a.repository(&id, 40).await?;
    db::change(&a.pool, a.viewer, p.id, Some(pid), None)
        .await
        .map_err(|_| ERROR)?
        .ok_or(HIDDEN)?;
    Ok(Status::NO_CONTENT)
}

fn full(tag: bool, name: &str) -> String {
    format!("refs/{}/{name}", if tag { "tags" } else { "heads" })
}
fn describe(
    tag: bool,
    name: String,
    target: String,
    default: &str,
    rules: &[db::Rule],
) -> RepositoryRef {
    let kind = if tag { "tag" } else { "branch" };
    let protected = rules
        .iter()
        .any(|r| r.kind == kind && names::matches(&r.pattern, &name));
    RepositoryRef {
        protected,
        default: !tag && name == default,
        name,
        target,
    }
}
async fn list<const TAG: bool>(
    a: Authorized,
    Path(id): Path<String>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = a.repository(&id, 20).await?;
    let after = page
        .cursor
        .as_deref()
        .map(|s| {
            let name = String::from_utf8(B64.decode(s).map_err(|_| BAD)?).map_err(|_| BAD)?;
            names::valid(&name, false).then_some(name).ok_or(BAD)
        })
        .transpose()?;
    let size = page.size()? + 1;
    let rows = storage::run(move || storage::list(p.id, TAG, after, size)).await?;
    let rules = db::rules(&a.pool, p.id, 0, None).await.map_err(|_| ERROR)?;
    let items = rows
        .into_iter()
        .map(|(name, target)| describe(TAG, name, target, &p.default_branch, &rules))
        .collect();
    page.respond(items, uri, |r| B64.encode(&r.name))
}
async fn create<const TAG: bool>(
    a: Authorized,
    Path(id): Path<String>,
    Json(r): Json<api::CreateRef>,
) -> Result<Json<RepositoryRef>> {
    let p = a.repository(&id, 30).await?;
    if !names::valid(&r.name, false) || !names::valid(&r.ref_name, false) {
        return Err(BAD);
    }
    let target = storage::run(move || storage::resolve(p.id, &r.ref_name)).await?;
    let update = RefUpdate {
        old_sha: ZERO.into(),
        new_sha: target.clone(),
        ref_name: full(TAG, &r.name),
    };
    let rules = edit(&a, p.id, update).await?;
    Ok(Json(describe(
        TAG,
        r.name,
        target,
        &p.default_branch,
        &rules,
    )))
}
async fn delete<const TAG: bool>(
    a: Authorized,
    Path((id, name)): Path<(String, String)>,
) -> Result<Status> {
    let p = a.repository(&id, 30).await?;
    if !names::valid(&name, false) {
        return Err(BAD);
    }
    let reference = full(TAG, &name);
    let update = storage::run(move || storage::deletion(p.id, reference)).await?;
    edit(&a, p.id, update).await?;
    Ok(Status::NO_CONTENT)
}
pub(crate) async fn edit(
    a: &Authorized,
    project_id: i64,
    update: RefUpdate,
) -> Result<Vec<db::Rule>> {
    let input = HookInput {
        project_id,
        user_id: a.viewer,
        updates: vec![update.clone()],
        push_options: Vec::new(),
    };
    let rules = hooks::check(&a.pool, &input, None, &Policy::Push).await?;
    storage::run(move || storage::write(project_id, update)).await?;
    if !post_receive(&a.pool, &input).await.allowed {
        return Err(ERROR);
    }
    Ok(rules)
}

/// Move a branch to a commit BGit prepared (merge, squash, fast-forward, rebase or
/// applied suggestions) on behalf of `user`: the protected-ref policy for this single
/// update first, then the compare-and-swap ref update, then the same post-receive
/// bookkeeping as a push. A concurrent change of the branch fails with 409.
pub(crate) async fn apply(
    pool: &PgPool,
    user: i64,
    project_id: i64,
    update: bigit_git::merge::RefUpdate,
    policy: Policy,
) -> Result<()> {
    apply_as(pool, user, project_id, update, policy, None).await
}

/// [`apply`] whose pipeline keeps its deploy jobs waiting for a person.
pub(crate) async fn apply_held(
    pool: &PgPool,
    user: i64,
    project_id: i64,
    update: bigit_git::merge::RefUpdate,
    policy: Policy,
) -> Result<()> {
    let hold = vec![crate::ci::create::HOLD_DEPLOY.to_owned()];
    apply_with(pool, user, project_id, update, policy, None, hold).await
}

/// [`apply`] with the caller's AI job identity (see `hooks::check_as`).
pub(crate) async fn apply_as(
    pool: &PgPool,
    user: i64,
    project_id: i64,
    update: bigit_git::merge::RefUpdate,
    policy: Policy,
    ai_job: Option<i64>,
) -> Result<()> {
    apply_with(pool, user, project_id, update, policy, ai_job, Vec::new()).await
}

async fn apply_with(
    pool: &PgPool,
    user: i64,
    project_id: i64,
    update: bigit_git::merge::RefUpdate,
    policy: Policy,
    ai_job: Option<i64>,
    push_options: Vec<String>,
) -> Result<()> {
    let input = HookInput {
        project_id,
        user_id: user,
        updates: vec![RefUpdate {
            ref_name: update.ref_name.clone(),
            old_sha: update.old_sha.clone(),
            new_sha: update.new_sha.clone(),
        }],
        push_options,
    };
    hooks::check_as(pool, &input, None, &policy, ai_job).await?;
    storage::run(move || {
        let root = storage::root(project_id)?;
        bigit_git::merge::update_ref(
            &root,
            &bigit_git::merge::Authorized::by_caller(user, &update),
        )
        .map_err(|e| match e {
            bigit_git::Error::Stale => Status::CONFLICT,
            bigit_git::Error::Invalid => BAD,
            _ => ERROR,
        })
    })
    .await?;
    if !post_receive(pool, &input).await.allowed {
        return Err(ERROR);
    }
    Ok(())
}

/// Delete a branch on behalf of `user` (removing a merged source branch) with the push
/// policy. A missing branch is not an error.
pub(crate) async fn delete_branch(
    pool: &PgPool,
    user: i64,
    project_id: i64,
    branch: &str,
) -> Result<()> {
    if !names::valid(branch, false) {
        return Err(BAD);
    }
    let reference = full(false, branch);
    let update = match storage::run(move || storage::deletion(project_id, reference)).await {
        Ok(update) => update,
        Err(HIDDEN) => return Ok(()),
        Err(e) => return Err(e),
    };
    let input = HookInput {
        project_id,
        user_id: user,
        updates: vec![update.clone()],
        push_options: Vec::new(),
    };
    hooks::check(pool, &input, None, &Policy::Push).await?;
    storage::run(move || storage::write(project_id, update)).await?;
    if !post_receive(pool, &input).await.allowed {
        return Err(ERROR);
    }
    Ok(())
}

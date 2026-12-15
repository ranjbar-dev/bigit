//! Group settings and lifecycle (GitLab: Group > Settings > General): name, path,
//! description and visibility, the 2FA policy, transfer, soft delete and restore. Owner
//! only; the 2FA policy and deletion also need sudo mode. Hidden groups answer 404.
use super::*;
use bigit_server::contract::{DeleteGroup, TransferGroup, UpdateGroup};
use db::groups::{self as lifecycle, GroupChange, GroupOutcome};

pub(super) fn register(mut app: Router) -> Router {
    app = api::group_security(app, update);
    app = api::delete_group(app, delete);
    app = api::restore_group(app, restore);
    api::transfer_group(app, transfer)
}

/// `GET /groups/{id}`: members, and limited viewers (a direct membership inside the
/// group); an old path of a renamed or moved group answers 308 to the new one once the
/// caller may see the group as it is now.
pub(super) async fn get(a: Authorized, id: String) -> Result<Response> {
    let key = lookup(&id)?;
    let by_path = matches!(key, Lookup::Path(_));
    match a.visible_group(key).await {
        Ok(group) => Ok(Json(group_json(group)).into_response()),
        Err(HIDDEN) if by_path => {
            let target = lifecycle::redirect(&a.pool, &id)
                .await
                .map_err(|_| DB)?
                .ok_or(HIDDEN)?;
            let group = a.visible_group(Lookup::Id(target)).await?;
            let location = format!("/api/v1/groups/{}", group.full_path.replace('/', "%2F"));
            Ok((Status::PERMANENT_REDIRECT, [("location", location)]).into_response())
        }
        Err(status) => Err(status),
    }
}

async fn applied(
    a: &Authorized,
    id: i64,
    outcome: std::result::Result<GroupOutcome, bigit_db::Error>,
) -> Result<Json<Group>> {
    let outcome = outcome.map_err(|e| {
        if db::is_conflict(&e) {
            Status::CONFLICT
        } else {
            DB
        }
    })?;
    match outcome {
        GroupOutcome::Applied(_) => Ok(Json(group_json(
            a.group(Lookup::Id(id), Action::Read).await?,
        ))),
        GroupOutcome::Hidden => Err(HIDDEN),
        GroupOutcome::Forbidden => Err(Status::FORBIDDEN),
        GroupOutcome::Conflict => Err(Status::CONFLICT),
    }
}

async fn update(
    a: Authorized,
    Path(id): Path<i64>,
    Json(input): Json<UpdateGroup>,
) -> Result<Json<Group>> {
    let current = a.group(Lookup::Id(id), Action::ManageProject).await?;
    let settings = input.name.is_some()
        || input.path.is_some()
        || input.description.is_some()
        || input.visibility.is_some();
    let security = input.require_2fa.is_some() || input.grace_days.is_some();
    if !settings && !security {
        return Err(BAD);
    }
    let segment = current.full_path.rsplit('/').next().ok_or(DB)?;
    validate(
        input.name.as_deref().unwrap_or(&current.name),
        input.path.as_deref().unwrap_or(segment),
    )?;
    if input
        .visibility
        .as_deref()
        .is_some_and(|v| !matches!(v, "private" | "internal"))
        || input.description.as_deref().is_some_and(|d| {
            d.chars().count() > 2000 || d.chars().any(|c| c.is_control() && c != '\n')
        })
        || input.grace_days.is_some_and(|d| !(0..=30).contains(&d))
    {
        return Err(BAD);
    }
    if security && !a.sudo() {
        return Err(Status::FORBIDDEN);
    }
    if settings {
        let outcome = lifecycle::apply(
            &a.pool,
            a.viewer,
            id,
            GroupChange::Update {
                name: input.name,
                path: input.path,
                description: input.description,
                visibility: input.visibility,
            },
        )
        .await;
        let _updated = applied(&a, id, outcome).await?;
    }
    if security {
        let required = input.require_2fa.unwrap_or(current.require_2fa);
        let days = input.grace_days.unwrap_or(current.grace_days);
        if !bigit_db::admin::group_policy(&a.pool, a.viewer, id, required, days)
            .await
            .map_err(|_| DB)?
        {
            return Err(Status::FORBIDDEN);
        }
    }
    Ok(Json(group_json(
        a.group(Lookup::Id(id), Action::Read).await?,
    )))
}

async fn delete(
    a: Authorized,
    Path(id): Path<i64>,
    Json(input): Json<DeleteGroup>,
) -> Result<Status> {
    let current = a.group(Lookup::Id(id), Action::ManageProject).await?;
    if !a.sudo() {
        return Err(Status::FORBIDDEN);
    }
    if !input.confirm.eq_ignore_ascii_case(&current.full_path) {
        return Err(BAD);
    }
    let outcome = lifecycle::apply(&a.pool, a.viewer, id, GroupChange::Delete).await;
    match outcome.map_err(|_| DB)? {
        GroupOutcome::Applied(_) => Ok(Status::NO_CONTENT),
        GroupOutcome::Hidden => Err(HIDDEN),
        GroupOutcome::Forbidden => Err(Status::FORBIDDEN),
        GroupOutcome::Conflict => Err(Status::CONFLICT),
    }
}

async fn restore(a: Authorized, Path(id): Path<i64>) -> Result<Json<Group>> {
    let level = lifecycle::restorable(&a.pool, a.viewer, id)
        .await
        .map_err(|_| DB)?
        .ok_or(HIDDEN)?;
    authorize(level, false, Action::ManageProject).map_err(|_| HIDDEN)?;
    let outcome = lifecycle::apply(&a.pool, a.viewer, id, GroupChange::Restore).await;
    applied(&a, id, outcome).await
}

async fn transfer(
    a: Authorized,
    Path(id): Path<i64>,
    Json(input): Json<TransferGroup>,
) -> Result<Json<Group>> {
    a.group(Lookup::Id(id), Action::ManageProject).await?;
    let parent = match input.group_id {
        Some(g) => Some(
            a.group(Lookup::Id(g), Action::ManageProject)
                .await?
                .namespace_id,
        ),
        None => None,
    };
    let outcome = lifecycle::apply(&a.pool, a.viewer, id, GroupChange::Transfer(parent)).await;
    applied(&a, id, outcome).await
}

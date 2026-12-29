use super::*;
use db::lifecycle::{self, Change, Outcome};

pub(super) fn register(mut app: Router) -> Router {
    app = api::update_project(app, update);
    app = api::delete_project(app, delete);
    app = api::transfer_project(app, transfer);
    app = api::archive_project(app, archive);
    app = api::unarchive_project(app, unarchive);
    api::restore_project(app, restore)
}

pub(super) async fn get(a: Authorized, id: String) -> Result<Response> {
    let key = lookup(&id)?;
    match a.project(key, Action::Read).await {
        Ok(project) => Ok(Json(project_json(project)).into_response()),
        Err(HIDDEN) if id.contains('/') => {
            let target = lifecycle::redirect(&a.pool, &id)
                .await
                .map_err(|_| DB)?
                .ok_or(HIDDEN)?;
            // Resolve by immutable ID and authorize the current project before
            // exposing its new location, including after visibility changes.
            let project = a.project(Lookup::Id(target), Action::Read).await?;
            let location = format!("/api/v1/projects/{}", project.full_path.replace('/', "%2F"));
            Ok((Status::PERMANENT_REDIRECT, [("location", location)]).into_response())
        }
        Err(status) => Err(status),
    }
}

async fn mutate(a: &Authorized, id: i64, change: Change) -> Result<Json<Project>> {
    match lifecycle::apply(&a.pool, a.viewer, id, change)
        .await
        .map_err(|e| {
            if db::is_conflict(&e) {
                Status::CONFLICT
            } else {
                DB
            }
        })? {
        Outcome::Applied(row) => Ok(Json(project_json(*row))),
        Outcome::Hidden => Err(HIDDEN),
        Outcome::Conflict => Err(Status::CONFLICT),
    }
}

/// Validated merge request settings from an update (GitLab: Settings > Merge requests).
fn merge_settings(input: &api::UpdateProject) -> Result<db::MergeSettings> {
    if input
        .merge_method
        .as_deref()
        .is_some_and(|m| !matches!(m, "merge" | "squash" | "ff"))
        || input
            .squash_option
            .as_deref()
            .is_some_and(|o| !matches!(o, "never" | "always" | "default_on" | "default_off"))
    {
        return Err(BAD);
    }
    Ok(db::MergeSettings {
        merge_method: input.merge_method.clone(),
        squash_option: input.squash_option.clone(),
        only_merge_if_threads_resolved: input.only_allow_merge_if_all_discussions_are_resolved,
        reset_approvals_on_push: input.reset_approvals_on_push,
        remove_source_branch_default: input.remove_source_branch_after_merge,
        only_merge_if_pipeline_succeeds: input.only_allow_merge_if_pipeline_succeeds,
        allow_merge_on_skipped_pipeline: input.allow_merge_on_skipped_pipeline,
        wiki_enabled: input.wiki_enabled,
        snippets_enabled: input.snippets_enabled,
    })
}

/// Name, path and visibility need Owner; the merge request settings and the wiki and
/// snippet toggles need Maintainer. A request with both is applied atomically and needs
/// Owner.
async fn update(
    a: Authorized,
    Path(id): Path<i64>,
    Json(input): Json<api::UpdateProject>,
) -> Result<Json<Project>> {
    let merge = merge_settings(&input)?;
    let general = input.name.is_some() || input.path.is_some() || input.visibility.is_some();
    if !general {
        if merge.is_empty() {
            return Err(BAD);
        }
        let current = a.project(Lookup::Id(id), Action::Read).await?;
        if current.level < 40 {
            return Err(Status::FORBIDDEN);
        }
        return match lifecycle::merge_settings(&a.pool, a.viewer, id, merge)
            .await
            .map_err(|_| DB)?
        {
            Outcome::Applied(row) => Ok(Json(project_json(*row))),
            Outcome::Hidden => Err(HIDDEN),
            Outcome::Conflict => Err(Status::CONFLICT),
        };
    }
    let current = a.project(Lookup::Id(id), Action::ManageProject).await?;
    validate(
        input.name.as_deref().unwrap_or(&current.name),
        input
            .path
            .as_deref()
            .unwrap_or(current.full_path.rsplit('/').next().ok_or(DB)?),
    )?;
    if input
        .visibility
        .as_deref()
        .is_some_and(|v| !matches!(v, "private" | "internal"))
    {
        return Err(BAD);
    }
    mutate(
        &a,
        id,
        Change::Update {
            name: input.name,
            path: input.path,
            visibility: input.visibility,
            merge,
        },
    )
    .await
}

async fn transfer(
    a: Authorized,
    Path(id): Path<i64>,
    Json(input): Json<api::TransferProject>,
) -> Result<Json<Project>> {
    a.project(Lookup::Id(id), Action::ManageProject).await?;
    if a.own_namespace(input.namespace_id).await?.is_none() {
        a.group(Lookup::Namespace(input.namespace_id), Action::ManageProject)
            .await?;
    }
    mutate(&a, id, Change::Transfer(input.namespace_id)).await
}

async fn archive(a: Authorized, Path(id): Path<i64>) -> Result<Json<Project>> {
    a.project(Lookup::Id(id), Action::ManageProject).await?;
    mutate(&a, id, Change::Archive(true)).await
}
async fn unarchive(a: Authorized, Path(id): Path<i64>) -> Result<Json<Project>> {
    a.project(Lookup::Id(id), Action::ManageProject).await?;
    mutate(&a, id, Change::Archive(false)).await
}
async fn delete(a: Authorized, Path(id): Path<i64>) -> Result<Status> {
    a.project(Lookup::Id(id), Action::ManageProject).await?;
    if !a.sudo {
        return Err(Status::FORBIDDEN);
    }
    let Json(_) = mutate(&a, id, Change::Delete).await?;
    Ok(Status::NO_CONTENT)
}
async fn restore(a: Authorized, Path(id): Path<i64>) -> Result<Json<Project>> {
    let level = lifecycle::restorable(&a.pool, a.viewer, id)
        .await
        .map_err(|_| DB)?
        .ok_or(HIDDEN)?;
    authorize(level, false, Action::ManageProject).map_err(|_| HIDDEN)?;
    mutate(&a, id, Change::Restore).await
}

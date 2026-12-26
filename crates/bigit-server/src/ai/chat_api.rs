//! HTTP handlers of the AI chat (`bigit_server::ai_api` is the contract).
//!
//! | Endpoint | Minimum |
//! |---|---|
//! | list and read chats | Reporter |
//! | options and plan limits, start a chat, send a message, open the preview | may push to the default branch (at least Developer) |
//! | rename and delete a chat | the chat's author (still Developer), Maintainer |
//!
//! Stopping a turn, its log and running it again are the AI task endpoints; starting a
//! manual job is the CI job endpoint, with its own checks.
use super::api::{project, views};
use super::chat::{self, Message};
use super::*;
use crate::namespaces::Authorized;
use axum::{
    Json, Router,
    extract::{Path, Query},
    response::{IntoResponse, Response},
};
use bigit_db::ai_chat as chats;
use bigit_server::ai_api as api;
use serde_json::Value;
use std::collections::HashMap;

/// Turns shown of one chat.
const TURNS: i64 = 100;

pub(super) fn register(app: Router) -> Router {
    let app = api::ai_chats(app, list);
    let app = api::ai_chat_options(app, options);
    let app = api::create_ai_chat(app, create);
    let app = api::ai_chat(app, show);
    let app = api::update_ai_chat(app, rename);
    let app = api::delete_ai_chat(app, delete);
    let app = api::create_ai_preview(app, preview);
    api::send_ai_chat_message(app, send)
}

/// Whoever started a chat, while they may still write in the project, and Maintainers.
fn may_manage(a: &Authorized, p: &db::Project, author: i64) -> bool {
    p.level >= MAINTAINER || (p.level >= DEVELOPER && author == a.viewer)
}

async fn chat_views(
    a: &Authorized,
    p: &db::Project,
    rows: Vec<chats::Chat>,
) -> Result<Vec<api::AiChat>> {
    let pool = &a.pool;
    let mut ids: Vec<i64> = rows.iter().map(|c| c.created_by).collect();
    ids.sort_unstable();
    ids.dedup();
    let users: HashMap<i64, db::User> = db::users(pool, &ids)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|u| (u.id, u))
        .collect();
    rows.into_iter()
        .map(|c| {
            let u = users.get(&c.created_by).ok_or(ERROR)?;
            Ok(api::AiChat {
                can_manage: !p.archived && may_manage(a, p, c.created_by),
                id: c.id,
                project_id: c.project_id,
                title: c.title,
                created_by: api::AiUser {
                    id: u.id,
                    username: u.username.clone(),
                    name: u.name.clone(),
                    avatar_path: u.avatar_path.clone(),
                },
                status: c.status,
                created_at: c.created_at,
                updated_at: c.updated_at,
            })
        })
        .collect()
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    cursor: Option<i64>,
    per_page: Option<i64>,
    search: Option<String>,
}

async fn list(a: Authorized, Path(id): Path<String>, Query(q): Query<Page>) -> Result<Response> {
    let p = project(&a, &id).await?;
    let size = q.per_page.unwrap_or(20);
    if !(1..=100).contains(&size) || q.cursor.is_some_and(|c| c <= 0) {
        return Err(BAD);
    }
    let search = q.search.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if search.is_some_and(|s| !service::text_ok(s, 200)) {
        return Err(BAD);
    }
    let mut rows = chats::chats(&a.pool, p.id, None, q.cursor, search, size + 1)
        .await
        .map_err(internal)?;
    let mut headers = axum::http::HeaderMap::new();
    if rows.len() as i64 > size {
        rows.truncate(size as usize);
        if let Some(last) = rows.last() {
            headers.insert("x-next-cursor", last.id.into());
        }
    }
    Ok((headers, Json(chat_views(&a, &p, rows).await?)).into_response())
}

/// What a chat turn shows besides its task.
struct Facts {
    attachments: Vec<api::AiChatAttachment>,
    page_notes: Vec<api::AiPageNote>,
    deploy: bool,
    fix_attempt: i16,
    commit_sha: Option<String>,
    commit_title: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    model_used: Option<String>,
    context_tokens: Option<i64>,
    context_window: Option<i64>,
}

fn rfc3339(epoch: i64) -> Option<String> {
    time::OffsetDateTime::from_unix_timestamp(epoch)
        .ok()?
        .format(&time::format_description::well_known::Rfc3339)
        .ok()
}

/// A window of the plan now: one that has reset since the last report is unused again.
fn window(used: Option<f64>, resets_at: Option<i64>, now: i64) -> Option<api::AiPlanWindow> {
    let used = used?;
    let over = resets_at.is_some_and(|t| t <= now);
    Some(api::AiPlanWindow {
        used_percent: if over {
            0.0
        } else {
            (used * 1000.0).round().clamp(0.0, 1000.0) / 10.0
        },
        resets_at: resets_at.filter(|_| !over).and_then(rfc3339),
    })
}

/// The choices of the composer and what is left of the plan. The plan belongs to the
/// operator: only those who can spend it see it.
async fn options(a: Authorized, Path(id): Path<String>) -> Result<Json<api::AiChatOptions>> {
    let p = project(&a, &id).await?;
    let settings = Settings::load(&a.pool).await?;
    service::permitted(&settings, &p, Kind::Chat)?;
    if !chat::may_push(&a.pool, &p, &p.default_branch).await? {
        return Err(DENIED);
    }
    let online = chats::runner_online(&a.pool, p.id, settings.runner_tag.as_deref())
        .await
        .map_err(internal)?;
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let limits = chats::limits(&a.pool)
        .await
        .map_err(internal)?
        .map(|l| api::AiPlanLimits {
            five_hour: window(l.five_hour_used, l.five_hour_resets_at, now),
            seven_day: window(l.seven_day_used, l.seven_day_resets_at, now),
            updated_at: rfc3339(l.updated_at).unwrap_or_default(),
            status: l.status,
        });
    let list = |all: &[&str]| all.iter().map(|s| (*s).to_owned()).collect();
    Ok(Json(api::AiChatOptions {
        models: list(&bigit_core::ai::CHAT_MODELS),
        efforts: list(&bigit_core::ai::CHAT_EFFORTS),
        runner_online: online,
        limits,
    }))
}

/// A chat of the project with its newest turns, their replies rendered for the viewer and
/// the pipelines of their commits, in a constant number of queries.
async fn detail(a: &Authorized, p: &db::Project, id: i64) -> Result<api::AiChatDetail> {
    let pool = &a.pool;
    let row = chats::chats(pool, p.id, Some(id), None, None, 1)
        .await
        .map_err(internal)?;
    let chat = chat_views(a, p, row).await?.pop().ok_or(HIDDEN)?;
    let mut rows = db::chat_turns(pool, id, None, TURNS + 1)
        .await
        .map_err(internal)?;
    let truncated = rows.len() as i64 > TURNS;
    if truncated {
        rows.remove(0);
    }
    let shas: Vec<String> = rows.iter().filter_map(|t| t.pushed_sha.clone()).collect();
    let pipelines = chats::pipelines(pool, p.id, &shas)
        .await
        .map_err(internal)?;
    let ids: Vec<i64> = pipelines.iter().map(|p| p.id).collect();
    let mut jobs: HashMap<i64, Vec<api::AiChatJob>> = HashMap::new();
    let listed = chats::jobs(pool, &ids, &p.ai_deploy_jobs)
        .await
        .map_err(internal)?;
    for j in listed {
        let deploys = chat::deploys(&j, p);
        jobs.entry(j.pipeline_id).or_default().push(api::AiChatJob {
            id: j.id,
            name: j.name,
            stage: j.stage,
            status: j.status,
            manual: j.manual,
            allow_failure: j.allow_failure,
            deploys,
        });
    }
    let mut by_sha: HashMap<String, api::AiChatPipeline> = pipelines
        .into_iter()
        .map(|p| {
            let jobs = jobs.remove(&p.id).unwrap_or_default();
            let view = api::AiChatPipeline {
                id: p.id,
                status: p.status,
                jobs,
            };
            (p.sha, view)
        })
        .collect();
    let field = |t: &db::Task, k: &str| {
        t.result
            .as_ref()
            .and_then(|r| r.get(k))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let replies: Vec<String> = rows
        .iter()
        .map(|t| field(t, "reply").unwrap_or_default())
        .collect();
    let ctx = crate::markdown::Context {
        viewer: a.viewer,
        project: Some((p.id, &p.full_path)),
    };
    let html = crate::markdown::render(pool, &ctx, replies).await?;
    let mut files: HashMap<i64, Vec<api::AiChatAttachment>> = HashMap::new();
    let last = rows.last().map_or(0, |t| t.id);
    let limit = TURNS * bigit_core::ai::MAX_CHAT_FILES as i64;
    for f in chats::files(pool, id, last, limit)
        .await
        .map_err(internal)?
    {
        let secret = bigit_storage::UploadSecret::parse(&f.secret).ok_or(ERROR)?;
        let path = bigit_storage::upload::markdown_path(&secret, &f.file_name);
        files
            .entry(f.task_id)
            .or_default()
            .push(api::AiChatAttachment {
                url: format!("/-/uploads/{}{}", p.id, path.trim_start_matches("/uploads")),
                name: f.file_name,
                size: f.size,
                image: matches!(f.kind.as_str(), "png" | "jpeg" | "gif" | "webp"),
            });
    }
    let facts: Vec<Facts> = rows
        .iter()
        .map(|t| Facts {
            attachments: files.remove(&t.id).unwrap_or_default(),
            page_notes: chat::notes(t),
            deploy: t.deploy,
            fix_attempt: t.fix_attempt,
            commit_sha: t.pushed_sha.clone(),
            commit_title: field(t, "commit_title"),
            model: t.model.clone(),
            effort: t.effort.clone(),
            model_used: t.model_used.clone(),
            context_tokens: t.context_tokens,
            context_window: t.context_window,
        })
        .collect();
    let turns = views(pool, rows)
        .await?
        .into_iter()
        .zip(html)
        .zip(facts)
        .map(|((task, html), f)| api::AiChatTurn {
            pipeline: f.commit_sha.as_ref().and_then(|s| by_sha.remove(s)),
            reply_html: Some(html).filter(|h| !h.is_empty()),
            task,
            fix_attempt: f.fix_attempt,
            commit_sha: f.commit_sha,
            commit_title: f.commit_title,
            attachments: f.attachments,
            page_notes: f.page_notes,
            deploy: f.deploy,
            model: f.model,
            effort: f.effort,
            model_used: f.model_used,
            context_tokens: f.context_tokens,
            context_window: f.context_window,
        })
        .collect();
    Ok(api::AiChatDetail {
        chat,
        turns,
        truncated,
    })
}

async fn show(
    a: Authorized,
    Path((id, chat)): Path<(String, i64)>,
) -> Result<Json<api::AiChatDetail>> {
    let p = project(&a, &id).await?;
    detail(&a, &p, chat).await.map(Json)
}

async fn message(
    a: Authorized,
    id: String,
    chat: Option<i64>,
    input: api::SendAiChatMessage,
) -> Result<Response> {
    let p = project(&a, &id).await?;
    let task = chat::send(
        &a.pool,
        a.viewer,
        p.id,
        chat,
        Message {
            text: &input.message,
            backend: input.backend.as_deref(),
            model: input.model.as_deref(),
            effort: input.effort.as_deref(),
            files: &input.attachments,
            notes: input.page_notes,
            deploy: input.deploy,
            retried_from: None,
        },
    )
    .await?;
    let chat = db::task(&a.pool, p.id, task)
        .await
        .map_err(internal)?
        .and_then(|t| t.chat_id)
        .ok_or(ERROR)?;
    Ok((Status::CREATED, Json(detail(&a, &p, chat).await?)).into_response())
}

async fn create(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::SendAiChatMessage>,
) -> Result<Response> {
    message(a, id, None, input).await
}

async fn send(
    a: Authorized,
    Path((id, chat)): Path<(String, i64)>,
    Json(input): Json<api::SendAiChatMessage>,
) -> Result<Response> {
    message(a, id, Some(chat), input).await
}

/// The chat, when the viewer may change it.
async fn managed(a: &Authorized, p: &db::Project, id: i64) -> Result<chats::Chat> {
    let chat = chats::chats(&a.pool, p.id, Some(id), None, None, 1)
        .await
        .map_err(internal)?
        .pop()
        .ok_or(HIDDEN)?;
    if !may_manage(a, p, chat.created_by) {
        return Err(DENIED);
    }
    if p.archived {
        return Err(CONFLICT);
    }
    Ok(chat)
}

async fn rename(
    a: Authorized,
    Path((id, chat)): Path<(String, i64)>,
    Json(input): Json<api::UpdateAiChat>,
) -> Result<Json<api::AiChat>> {
    let p = project(&a, &id).await?;
    let mut row = managed(&a, &p, chat).await?;
    if input.title.chars().count() > 200 {
        return Err(BAD);
    }
    let title = chat::title(&input.title);
    if title.is_empty() || title.chars().any(char::is_control) {
        return Err(BAD);
    }
    if !chats::rename(&a.pool, p.id, chat, &title)
        .await
        .map_err(internal)?
    {
        return Err(HIDDEN);
    }
    row.title = title;
    let view = chat_views(&a, &p, vec![row]).await?.pop().ok_or(ERROR)?;
    Ok(Json(view))
}

async fn delete(a: Authorized, Path((id, chat)): Path<(String, i64)>) -> Result<Status> {
    let p = project(&a, &id).await?;
    managed(&a, &p, chat).await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    if !chats::delete(&mut tx, p.id, chat).await.map_err(internal)? {
        return Err(CONFLICT);
    }
    db::audit(
        &mut tx,
        a.viewer,
        None,
        "ai.chat_deleted",
        "project",
        Some(p.id),
        serde_json::json!({"chat_id": chat}),
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

/// A single-use link that opens the project's site in the preview.
async fn preview(a: Authorized, Path(id): Path<String>) -> Result<Response> {
    let p = project(&a, &id).await?;
    let settings = Settings::load(&a.pool).await?;
    service::permitted(&settings, &p, Kind::Chat)?;
    if !chat::may_push(&a.pool, &p, &p.default_branch).await? {
        return Err(DENIED);
    }
    let view = crate::preview::open(&a.pool, a.viewer, &p).await?;
    Ok((Status::CREATED, Json(view)).into_response())
}

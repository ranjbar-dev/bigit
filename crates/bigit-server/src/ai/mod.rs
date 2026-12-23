//! AI assist (M8, docs/AI_AGENTS.md).
//!
//! * `service`: who may start which task, quotas, and the AI pipeline with its one `agent`
//!   job. Triggers: the API, `@bigit-bot` mentions, automatic merge request review.
//! * `context` and `prompt`: what the agent sees, computed with the requester's
//!   permissions at dispatch; untrusted text is fenced and redacted.
//! * `chat`: conversations whose changes go to the default branch as the requester, and
//!   the repair of their failed pipelines.
//! * `runner`: the agent job's payload and AI job token, the result submission, and the
//!   end of the task when its pipeline finishes.
//! * `apply`: validates the agent's output again and acts on it as `bigit-bot`.
//! * `api`: the HTTP handlers.
//!
//! The model is never trusted. What the bot can do is bounded by its credentials: the AI
//! job token reads the task's repository and pushes only to the task's `ai/` branch, there
//! are no CI variables in the job, and the server alone writes comments and merge
//! requests after validating the output.
use axum::http::StatusCode as Status;
use bigit_core::ai::{Backend, Kind};
use bigit_db::{PgPool, ai as db};
use serde::{Deserialize, Serialize};

mod api;
pub(crate) mod apply;
pub(crate) mod chat;
mod chat_api;
mod context;
pub(crate) mod prompt;
pub(crate) mod runner;
pub(crate) mod service;
#[cfg(test)]
mod tests;

pub(crate) use runner::{dispatch, pipeline_finished};
pub(crate) use service::{BOT, Comment as Mention, asks_bot, auto_review, mentioned};

pub(crate) type Result<T> = std::result::Result<T, Status>;
pub(crate) const BAD: Status = Status::BAD_REQUEST;
pub(crate) const DENIED: Status = Status::FORBIDDEN;
pub(crate) const HIDDEN: Status = Status::NOT_FOUND;
pub(crate) const CONFLICT: Status = Status::CONFLICT;
pub(crate) const UNPROCESSABLE: Status = Status::UNPROCESSABLE_ENTITY;
pub(crate) const ERROR: Status = Status::INTERNAL_SERVER_ERROR;

pub(crate) fn internal<E: std::fmt::Display>(e: E) -> Status {
    tracing::error!(error = %e, "ai request failed");
    ERROR
}

pub(crate) const REPORTER: i16 = 20;
pub(crate) const DEVELOPER: i16 = 30;
pub(crate) const MAINTAINER: i16 = 40;

/// The API routes (inside the usual API layers).
pub fn register(app: axum::Router) -> axum::Router {
    chat_api::register(api::register(app))
}

/// The runner's result submission (outside the API layers, like the runner protocol).
pub fn register_runner(app: axum::Router) -> axum::Router {
    runner::register(app)
}

/// Instance AI settings (`instance_settings` key `ai`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    pub enabled: bool,
    pub paused: bool,
    pub default_backend: String,
    pub backends: Vec<String>,
    pub runner_tag: Option<String>,
    pub project_daily_limit: Option<i64>,
    pub user_daily_limit: Option<i64>,
    pub instance_daily_limit: Option<i64>,
    pub project_concurrency: i64,
    pub timeout_minutes: i64,
    pub max_turns: i64,
    /// `max_turns` of a chat turn, which builds and tests before it answers.
    pub chat_max_turns: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            paused: false,
            default_backend: "claude".into(),
            backends: vec!["claude".into(), "codex".into()],
            runner_tag: None,
            project_daily_limit: Some(50),
            user_daily_limit: Some(20),
            instance_daily_limit: Some(500),
            project_concurrency: 2,
            timeout_minutes: 30,
            max_turns: 40,
            chat_max_turns: 200,
        }
    }
}

impl Settings {
    pub(crate) async fn load(pool: &PgPool) -> Result<Self> {
        match db::instance_settings(pool).await.map_err(internal)? {
            Some(v) => serde_json::from_value(v).map_err(internal),
            None => Ok(Self::default()),
        }
    }

    /// Valid values only (the admin form and stored settings).
    pub(crate) fn valid(&self) -> bool {
        let limit = |v: Option<i64>| v.is_none_or(|n| (1..=100_000).contains(&n));
        Backend::parse(&self.default_backend).is_some()
            && !self.backends.is_empty()
            && self.backends.len() <= 2
            && self.backends.iter().all(|b| Backend::parse(b).is_some())
            && self.backends.contains(&self.default_backend)
            && self.runner_tag.as_deref().is_none_or(|t| {
                !t.is_empty()
                    && t.len() <= 255
                    && !t.contains(',')
                    && !t.chars().any(char::is_control)
            })
            && limit(self.project_daily_limit)
            && limit(self.user_daily_limit)
            && limit(self.instance_daily_limit)
            && (1..=20).contains(&self.project_concurrency)
            && (5..=180).contains(&self.timeout_minutes)
            && (1..=200).contains(&self.max_turns)
            && (1..=500).contains(&self.chat_max_turns)
    }

    pub(crate) fn active(&self) -> bool {
        self.enabled && !self.paused
    }
}

/// `true` when the project allows `kind`.
pub(crate) fn kind_allowed(project: &db::Project, kind: Kind) -> bool {
    project.ai_kinds.iter().any(|k| k == kind.as_str())
}

/// The backend a task uses: the request, then the project, then the instance default.
pub(crate) fn backend(
    settings: &Settings,
    project: &db::Project,
    requested: Option<&str>,
) -> Result<Backend> {
    let name = requested
        .or(project.ai_backend.as_deref())
        .unwrap_or(&settings.default_backend);
    let backend = Backend::parse(name).ok_or(BAD)?;
    if !settings.backends.iter().any(|b| b == name) {
        return Err(BAD);
    }
    Ok(backend)
}

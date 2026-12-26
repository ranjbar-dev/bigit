//! HTTP contract for AI assist (M8, PRD AI-1…AI-6, docs/AI_AGENTS.md): project AI
//! settings, AI tasks (create, list, show, log, cancel, retry), the instance AI settings
//! and usage (administrators), and the agent runner's result submission.
//!
//! Tasks run as CI jobs on an `agent` runner, but their pipelines and jobs are not part of
//! the project's CI views: an AI task's log and result are served here, to Reporter+
//! members who can also read the task's target.
use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, patch, post, put},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

/// Instance AI settings (Admin → AI). Changes are audited (`ai.settings`).
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiSettings {
    /// AI assist is available on this instance (projects must also enable it).
    pub enabled: bool,
    /// Pauses every new AI task instance-wide (running tasks finish).
    pub paused: bool,
    /// `claude` or `codex`: the backend of projects that do not choose one.
    pub default_backend: String,
    /// Backends the agent runners offer (`claude`, `codex`).
    pub backends: Vec<String>,
    /// Tag that agent runners carry; AI jobs only run on runners with it (empty: any agent
    /// runner).
    pub runner_tag: Option<String>,
    /// Tasks per project in any 24 hours (null: unlimited).
    pub project_daily_limit: Option<i64>,
    /// Tasks a user may start in any 24 hours (null: unlimited).
    pub user_daily_limit: Option<i64>,
    /// Tasks on the whole instance in any 24 hours (null: unlimited).
    pub instance_daily_limit: Option<i64>,
    /// Queued or running tasks per project (1 to 20).
    pub project_concurrency: i64,
    /// Hard time limit of one task, in minutes (5 to 180).
    pub timeout_minutes: i64,
    /// Conversation turns the CLI may take (1 to 200).
    pub max_turns: i64,
    /// Turns the CLI may take for one chat message (1 to 500).
    pub chat_max_turns: i64,
}

/// A project's AI settings (Settings → AI).
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectAiSettings {
    /// The project enabled AI assist.
    pub enabled: bool,
    /// AI tasks can be started now: the instance and the project enabled AI and the
    /// instance is not paused.
    pub available: bool,
    /// `claude`, `codex`, or null for the instance default.
    pub backend: Option<String>,
    /// The backend new tasks use when the request does not choose one.
    pub effective_backend: String,
    /// Backends a request may choose.
    pub backends: Vec<String>,
    /// Review merge requests automatically when they are opened or marked ready.
    pub auto_review: bool,
    /// Task kinds allowed in this project.
    pub kinds: Vec<String>,
    /// Tasks per day for this project (null: the instance limit).
    pub daily_limit: Option<i32>,
    /// Tasks per user per day in this project (null: the instance limit).
    pub user_daily_limit: Option<i32>,
    /// The viewer can write in the AI chat: AI is available, the `chat` kind is allowed and
    /// the viewer may push to the default branch.
    pub can_chat: bool,
    /// The project's site, shown next to the chat through the preview proxy.
    pub site_url: Option<String>,
    /// Names of the jobs that deploy; empty: jobs with an `environment`.
    pub deploy_jobs: Vec<String>,
    /// What the chat's deploy switch starts with.
    pub deploy_default: bool,
    /// The instance has a preview host, so a site can be shown.
    pub preview_available: bool,
}

/// Change a project's AI settings (Maintainer). Omitted fields keep their value.
#[derive(Clone, Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateProjectAiSettings {
    pub enabled: Option<bool>,
    /// `claude`, `codex`, or an empty string for the instance default.
    pub backend: Option<String>,
    pub auto_review: Option<bool>,
    pub kinds: Option<Vec<String>>,
    /// 0 clears the project limit.
    pub daily_limit: Option<i32>,
    /// 0 clears the project limit.
    pub user_daily_limit: Option<i32>,
    /// An `https://` address (plain HTTP and private addresses only when an administrator
    /// allowed them for outbound requests); an empty string removes it.
    pub site_url: Option<String>,
    /// At most 10 job names.
    pub deploy_jobs: Option<Vec<String>>,
    pub deploy_default: Option<bool>,
}

/// Start an AI task (Developer+).
///
/// | `kind` | `target_type` / `target_id` | Other fields |
/// |---|---|---|
/// | `mr_review` | `merge_request` / MR iid | `instructions` |
/// | `mention_answer` | `issue` or `merge_request` / iid | `instructions` (the question, required) |
/// | `implement_issue` | `issue` / issue iid | `instructions` |
/// | `fix_pipeline` | `ci_job` / failed job id | `instructions` |
/// | `mr_description` | `merge_request` / MR iid, or `project` with `source_branch` and `target_branch` | `apply` |
/// | `release_notes` | `project` | `from_ref`, `to_ref` |
/// | `triage` | `issue` / issue iid | |
/// | `ci_convert` | `project` | `content`, `from` (`gitlab` or `github`) |
/// | `cve_fix` | `image_scan` / scan id | `vulnerability_id` |
#[derive(Clone, Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateAiTask {
    pub kind: String,
    /// `merge_request`, `issue`, `ci_job`, `project` or `image_scan`.
    pub target_type: String,
    /// The iid (issues, merge requests) or id (jobs, scans); omitted for `project`.
    pub target_id: Option<i64>,
    /// `claude` or `codex` (default: the project's backend).
    pub backend: Option<String>,
    /// The requester's question or instructions (at most 4000 characters).
    pub instructions: Option<String>,
    /// `mr_description` on a merge request: replace its title and description with the
    /// result (needs permission to edit the merge request).
    pub apply: Option<bool>,
    pub source_branch: Option<String>,
    pub target_branch: Option<String>,
    pub from_ref: Option<String>,
    pub to_ref: Option<String>,
    /// `ci_convert`: the configuration to convert (at most 128 KiB).
    pub content: Option<String>,
    /// `ci_convert`: `gitlab` or `github`.
    pub from: Option<String>,
    /// `cve_fix`: the scan finding.
    pub vulnerability_id: Option<String>,
}

/// Something an AI task produced.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiTaskLink {
    /// `note` (a comment or diff thread), `merge_request` or `branch`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Note or merge request id (null for a branch).
    pub id: Option<i64>,
    /// Merge request iid.
    pub iid: Option<i64>,
    /// Discussion of a note.
    pub discussion_id: Option<i64>,
    /// Branch name.
    pub name: Option<String>,
}

/// A user reference.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiUser {
    pub id: i64,
    pub username: String,
    pub name: String,
    #[serde(default)]
    pub avatar_path: Option<String>,
}

/// An AI task.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiTask {
    pub id: i64,
    pub project_id: i64,
    pub kind: String,
    pub backend: String,
    /// `queued`, `running`, `succeeded`, `failed` or `canceled`.
    pub status: String,
    /// `api` (a button or API call), `mention` (`@bigit-bot` in a comment) or `auto`
    /// (automatic merge request review).
    pub trigger: String,
    pub target_type: String,
    /// iid for issues and merge requests, id otherwise (null for `project`).
    pub target_id: Option<i64>,
    pub requested_by: AiUser,
    /// The requester's question or instructions.
    pub instructions: Option<String>,
    /// Why the task failed (fixed text, never agent output).
    pub error: Option<String>,
    /// The `ai/` branch of tasks that change code.
    pub branch: Option<String>,
    /// The agent job (its log: `GET …/ai/tasks/{task_id}/log`; live updates: the
    /// `job:<id>` event topic).
    pub job_id: Option<i64>,
    /// The draft merge request the task opened.
    pub merge_request_iid: Option<i64>,
    pub links: Vec<AiTaskLink>,
    /// The validated output (schema per kind, docs/AI_AGENTS.md §2), when the task
    /// succeeded.
    #[schema(value_type = Option<Object>)]
    pub result: Option<serde_json::Value>,
    pub cost_usd: Option<f64>,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
    pub duration_ms: Option<i64>,
    pub retried_from_id: Option<i64>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

/// A conversation of a project's AI chat.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiChat {
    pub id: i64,
    pub project_id: i64,
    /// The start of the first message.
    pub title: String,
    pub created_by: AiUser,
    /// The newest turn's task status: `queued`, `running`, `succeeded`, `failed` or
    /// `canceled`.
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
    /// The viewer may rename and delete the chat (whoever started it, and Maintainers).
    pub can_manage: bool,
}

/// A manual, failed or deploy job of the pipeline a chat's commit started.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiChatJob {
    pub id: i64,
    pub name: String,
    pub stage: String,
    pub status: String,
    /// Runs only when a person starts it (`POST /projects/{id}/jobs/{job_id}/play`).
    pub manual: bool,
    pub allow_failure: bool,
    /// Deploys the project (`ProjectAiSettings.deploy_jobs`).
    pub deploys: bool,
}

/// The pipeline of a chat's commit.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiChatPipeline {
    pub id: i64,
    pub status: String,
    /// The manual jobs, the deploy jobs and the jobs that failed, in pipeline order.
    pub jobs: Vec<AiChatJob>,
}

/// A file attached to a chat message.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiChatAttachment {
    pub name: String,
    /// Where the file is served: `/-/uploads/<project_id>/<secret>/<name>`.
    pub url: String,
    pub size: i64,
    /// A PNG, JPEG, GIF or WebP image.
    pub image: bool,
}

/// What a member can choose in the chat, and what is left of the Claude plan.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiChatOptions {
    /// Model aliases, each the newest model of its family.
    pub models: Vec<String>,
    /// Effort levels, lowest first.
    pub efforts: Vec<String>,
    /// An agent runner that takes this project's messages is online.
    pub runner_online: bool,
    /// Null until a run reported them, and with an API key (no plan).
    pub limits: Option<AiPlanLimits>,
}

/// The usage limits of the runner's Claude plan, as of the last run.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiPlanLimits {
    /// `allowed`, `allowed_warning` or `rejected`.
    pub status: String,
    pub five_hour: Option<AiPlanWindow>,
    pub seven_day: Option<AiPlanWindow>,
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiPlanWindow {
    /// 0 to 100.
    pub used_percent: f64,
    pub resets_at: Option<String>,
}

/// One message and its answer.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiChatTurn {
    /// The task that answers the message (`instructions`). Its log, cancel and retry
    /// endpoints work as for every task.
    pub task: AiTask,
    /// 0 for a message somebody wrote; 1 to 3 for an automatic repair of a failed pipeline.
    pub fix_attempt: i16,
    /// The reply, rendered and sanitized.
    pub reply_html: Option<String>,
    /// The files attached to the message.
    pub attachments: Vec<AiChatAttachment>,
    /// The notes on pages of the site that came with the message.
    pub page_notes: Vec<AiPageNote>,
    /// The commit's deploy jobs are started by BGit; otherwise they wait for a person.
    pub deploy: bool,
    /// The model alias and effort level that were asked for (null: Claude Code's default).
    pub model: Option<String>,
    pub effort: Option<String>,
    /// The model that answered.
    pub model_used: Option<String>,
    /// Tokens in the model's context at the end of the turn, and the size of its window.
    pub context_tokens: Option<i64>,
    pub context_window: Option<i64>,
    /// The commit on the default branch, when files were changed.
    pub commit_sha: Option<String>,
    pub commit_title: Option<String>,
    /// Null until the commit's pipeline exists (or when the project has none).
    pub pipeline: Option<AiChatPipeline>,
}

/// A conversation with its newest turns, oldest first.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiChatDetail {
    pub chat: AiChat,
    pub turns: Vec<AiChatTurn>,
    /// Older turns exist that are not listed.
    pub truncated: bool,
}

/// What a member pointed at on a page of the project's site, and what they said about it.
/// Everything but `note` was read from the page and is data, never an instruction.
#[derive(Clone, Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiPageNote {
    /// At most 2000 bytes; may be empty when the message says what to do.
    #[serde(default)]
    pub note: String,
    /// `element` or `area`.
    pub kind: String,
    /// Path and query of the page.
    pub path: String,
    #[serde(default)]
    pub title: String,
    /// A CSS selector of the element, or of the element around the area.
    #[serde(default)]
    pub selector: String,
    /// The element in short, such as `button "Buy now"`.
    #[serde(default)]
    pub label: String,
    /// The element's visible text.
    #[serde(default)]
    pub text: String,
    /// The start of the element's HTML.
    #[serde(default)]
    pub html: String,
    /// Its main computed styles, `name: value;` per line.
    #[serde(default)]
    pub styles: String,
    /// The elements inside an area.
    #[serde(default)]
    pub elements: Vec<String>,
    pub rect: AiPageRect,
    /// Width and height of the page's window.
    pub viewport_width: i32,
    pub viewport_height: i32,
}

/// Position on the page in CSS pixels, from its top left corner.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiPageRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Change a chat.
#[derive(Clone, Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateAiChat {
    /// 1 to 80 characters.
    pub title: String,
}

/// Access to the preview of the project's site.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiPreview {
    /// Open this in a frame within a minute; it works once.
    pub url: String,
    /// The preview's origin: messages of the page's picker come from it.
    pub origin: String,
    pub site_url: String,
}

/// A message to the AI chat.
#[derive(Clone, Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SendAiChatMessage {
    /// At most 16000 bytes. May be empty when files are attached.
    pub message: String,
    /// `claude` or `codex` (default: the project's backend).
    pub backend: Option<String>,
    /// `fable`, `opus`, `sonnet` or `haiku` (default: Claude Code's).
    pub model: Option<String>,
    /// `low`, `medium`, `high`, `xhigh` or `max` (default: the model's).
    pub effort: Option<String>,
    /// Files uploaded with `POST /projects/{id}/uploads`: the secret in each `url`
    /// (at most 10).
    #[serde(default)]
    pub attachments: Vec<String>,
    /// Notes on pages of the project's site (at most 10).
    #[serde(default)]
    pub page_notes: Vec<AiPageNote>,
    /// Start the commit's deploy jobs, instead of leaving them to a person (default: the
    /// project's `deploy_default`).
    pub deploy: Option<bool>,
}

/// Tasks per day, project, user and kind.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiUsageRow {
    /// `YYYY-MM-DD` (UTC).
    pub day: String,
    pub project_id: i64,
    pub project_path: String,
    pub user_id: i64,
    pub username: String,
    pub kind: String,
    pub tasks: i64,
    pub succeeded: i64,
    pub failed: i64,
    pub cost_usd: Option<f64>,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
}

/// A runner offering the `agent` executor.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiRunner {
    pub id: i64,
    pub description: String,
    pub tags: Vec<String>,
    pub paused: bool,
    /// Contacted the server in the last two hours.
    pub online: bool,
    pub contacted_at: Option<String>,
}

/// Admin → AI usage and agent runner status.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiUsage {
    pub rows: Vec<AiUsageRow>,
    pub runners: Vec<AiRunner>,
}

/// What an agent CLI reported about its run (all optional).
#[derive(Clone, Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiResultUsage {
    pub cost_usd: Option<f64>,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
    pub duration_ms: Option<i64>,
}

/// The commit a write task's runner pushed to the task's `ai/` branch.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiResultPushed {
    pub branch: String,
    pub sha: String,
}

/// Body of `PUT /api/v1/runner/jobs/{id}/ai_result` (`JOB-TOKEN`: the AI job token).
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiResult {
    /// The agent's `result.json`, validated against the task kind's schema.
    #[schema(value_type = Object)]
    pub output: serde_json::Value,
    #[serde(default)]
    pub usage: AiResultUsage,
    pub pushed: Option<AiResultPushed>,
}

/// The applied result.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AiResultApplied {
    pub task_id: i64,
    pub status: String,
}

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
    project_ai_settings,
    get,
    "/api/v1/projects/{id}/ai/settings",
    params(("id" = String, Path)),
    responses(
        (status = 200, body = ProjectAiSettings),
        (
            status = 404,
            description = "Not found or no access (Reporter+)"
        )
    )
);
endpoint!(
    update_project_ai_settings,
    put,
    "/api/v1/projects/{id}/ai/settings",
    params(("id" = String, Path)),
    request_body = UpdateProjectAiSettings,
    responses(
        (status = 200, body = ProjectAiSettings),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Maintainer required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    create_ai_task,
    post,
    "/api/v1/projects/{id}/ai/tasks",
    params(("id" = String, Path)),
    request_body = CreateAiTask,
    responses(
        (status = 201, body = AiTask),
        (status = 400, description = "Invalid input"),
        (
            status = 403,
            description = "Developer required, AI disabled or paused, or kind not allowed"
        ),
        (
            status = 404,
            description = "Project or target not found or not readable"
        ),
        (status = 409, description = "Archived project"),
        (
            status = 422,
            description = "The target cannot be used (for example a job that did not fail)"
        ),
        (
            status = 429,
            description = "Quota reached or too many tasks running"
        )
    )
);
endpoint!(
    ai_tasks,
    get,
    "/api/v1/projects/{id}/ai/tasks",
    params(
        ("id" = String, Path),
        ("status" = Option<String>, Query),
        (
            "kind" = Option<String>,
            Query,
            description = "mr_review, mention_answer, implement_issue, fix_pipeline, mr_description, release_notes, triage, ci_convert, cve_fix or chat"
        ),
        ("target_type" = Option<String>, Query),
        ("target_id" = Option<i64>, Query),
        ("cursor" = Option<i64>, Query, description = "Tasks with a smaller id (keyset)"),
        ("per_page" = Option<i64>, Query)
    ),
    responses(
        (
            status = 200,
            body = [AiTask],
            description = "Newest first; `X-Next-Cursor` and `Link` when there are more"
        ),
        (status = 400, description = "Invalid input"),
        (status = 404, description = "Not found or no access (Reporter+)")
    )
);
endpoint!(
    ai_task,
    get,
    "/api/v1/projects/{id}/ai/tasks/{task_id}",
    params(("id" = String, Path), ("task_id" = i64, Path)),
    responses(
        (status = 200, body = AiTask),
        (status = 404, description = "Not found or no access")
    )
);
endpoint!(
    ai_task_log,
    get,
    "/api/v1/projects/{id}/ai/tasks/{task_id}/log",
    params(("id" = String, Path), ("task_id" = i64, Path)),
    responses(
        (
            status = 200,
            content_type = "text/plain",
            body = String,
            description = "The agent job's log"
        ),
        (status = 404, description = "Not found or no access")
    )
);
endpoint!(
    cancel_ai_task,
    post,
    "/api/v1/projects/{id}/ai/tasks/{task_id}/cancel",
    params(("id" = String, Path), ("task_id" = i64, Path)),
    responses(
        (status = 200, body = AiTask),
        (status = 403, description = "Developer required"),
        (status = 404, description = "Not found or no access"),
        (status = 409, description = "The task already finished")
    )
);
endpoint!(
    retry_ai_task,
    post,
    "/api/v1/projects/{id}/ai/tasks/{task_id}/retry",
    params(("id" = String, Path), ("task_id" = i64, Path)),
    responses(
        (status = 201, body = AiTask, description = "The new task"),
        (
            status = 403,
            description = "Developer required, or AI disabled or paused"
        ),
        (status = 404, description = "Not found or no access"),
        (status = 409, description = "The task has not finished"),
        (
            status = 429,
            description = "Quota reached or too many tasks running"
        )
    )
);
endpoint!(
    ai_chats,
    get,
    "/api/v1/projects/{id}/ai/chats",
    params(
        ("id" = String, Path),
        ("cursor" = Option<i64>, Query, description = "Chats with a smaller id (keyset)"),
        ("search" = Option<String>, Query, description = "Text in the title or a message (at most 200 bytes)"),
        ("per_page" = Option<i64>, Query)
    ),
    responses(
        (
            status = 200,
            body = [AiChat],
            description = "Newest first; `X-Next-Cursor` when there are more"
        ),
        (status = 400, description = "Invalid input"),
        (status = 404, description = "Not found or no access (Reporter+)")
    )
);
endpoint!(
    update_ai_chat,
    patch,
    "/api/v1/projects/{id}/ai/chats/{chat_id}",
    params(("id" = String, Path), ("chat_id" = i64, Path)),
    request_body = UpdateAiChat,
    responses(
        (status = 200, body = AiChat),
        (status = 400, description = "Invalid title"),
        (
            status = 403,
            description = "Neither the chat's author nor a Maintainer"
        ),
        (status = 404, description = "Not found or no access"),
        (status = 409, description = "Archived project")
    )
);
endpoint!(
    delete_ai_chat,
    delete,
    "/api/v1/projects/{id}/ai/chats/{chat_id}",
    params(("id" = String, Path), ("chat_id" = i64, Path)),
    responses(
        (
            status = 204,
            description =
                "Messages, replies and attachment links are gone; commits and pipelines stay"
        ),
        (
            status = 403,
            description = "Neither the chat's author nor a Maintainer"
        ),
        (status = 404, description = "Not found or no access"),
        (
            status = 409,
            description = "The AI is working in the chat, or archived project"
        )
    )
);
endpoint!(
    create_ai_preview,
    post,
    "/api/v1/projects/{id}/ai/preview",
    params(("id" = String, Path)),
    responses(
        (status = 201, body = AiPreview),
        (
            status = 403,
            description = "The viewer may not write in the chat"
        ),
        (status = 404, description = "Not found or no access"),
        (status = 409, description = "Archived project"),
        (
            status = 422,
            description = "The project has no site address, or the instance no preview host"
        )
    )
);
endpoint!(
    ai_chat_options,
    get,
    "/api/v1/projects/{id}/ai/chat_options",
    params(("id" = String, Path)),
    responses(
        (status = 200, body = AiChatOptions),
        (
            status = 403,
            description = "The viewer may not write in the chat"
        ),
        (status = 404, description = "Not found or no access")
    )
);
endpoint!(
    create_ai_chat,
    post,
    "/api/v1/projects/{id}/ai/chats",
    params(("id" = String, Path)),
    request_body = SendAiChatMessage,
    responses(
        (
            status = 201,
            body = AiChatDetail,
            description = "The new chat with its first turn"
        ),
        (status = 400, description = "Invalid input"),
        (
            status = 403,
            description =
                "The viewer may not push to the default branch, or AI or the chat kind is off"
        ),
        (status = 404, description = "Not found or no access"),
        (status = 409, description = "Archived project"),
        (status = 422, description = "The repository is empty"),
        (
            status = 429,
            description = "Quota reached or too many tasks running"
        )
    )
);
endpoint!(
    ai_chat,
    get,
    "/api/v1/projects/{id}/ai/chats/{chat_id}",
    params(("id" = String, Path), ("chat_id" = i64, Path)),
    responses(
        (status = 200, body = AiChatDetail),
        (
            status = 404,
            description = "Not found or no access (Reporter+)"
        )
    )
);
endpoint!(
    send_ai_chat_message,
    post,
    "/api/v1/projects/{id}/ai/chats/{chat_id}/messages",
    params(("id" = String, Path), ("chat_id" = i64, Path)),
    request_body = SendAiChatMessage,
    responses(
        (status = 201, body = AiChatDetail),
        (status = 400, description = "Invalid input"),
        (
            status = 403,
            description =
                "The viewer may not push to the default branch, or AI or the chat kind is off"
        ),
        (status = 404, description = "Not found or no access"),
        (
            status = 409,
            description = "The chat still works on its last message, or the project is archived"
        ),
        (status = 422, description = "The repository is empty"),
        (
            status = 429,
            description = "Quota reached or too many tasks running"
        )
    )
);
endpoint!(
    admin_ai_settings,
    get,
    "/api/v1/admin/ai/settings",
    responses(
        (status = 200, body = AiSettings),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Administrator with recent re-authentication required"
        )
    )
);
endpoint!(
    update_admin_ai_settings,
    put,
    "/api/v1/admin/ai/settings",
    request_body = AiSettings,
    responses(
        (status = 200, body = AiSettings),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Administrator with recent re-authentication required"
        )
    )
);
endpoint!(
    admin_ai_usage,
    get,
    "/api/v1/admin/ai/usage",
    params(("days" = Option<i32>, Query, description = "1 to 90 (default 30)")),
    responses(
        (status = 200, body = AiUsage),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Administrator with recent re-authentication required"
        )
    )
);
endpoint!(
    runner_ai_result,
    put,
    "/api/v1/runner/jobs/{id}/ai_result",
    params(
        ("id" = i64, Path),
        (
            "JOB-TOKEN" = String,
            Header,
            description = "The AI job token"
        )
    ),
    request_body = AiResult,
    responses(
        (status = 200, body = AiResultApplied),
        (status = 400, description = "Invalid input"),
        (
            status = 403,
            description =
                "Not this job's live AI job token (the Job-Status header carries the job state)"
        ),
        (status = 409, description = "The task already finished"),
        (
            status = 422,
            description = "The output does not match the task kind's schema, or the pushed branch is wrong; the task fails"
        )
    )
);

endpoint!(
    runner_ai_usage,
    put,
    "/api/v1/runner/jobs/{id}/ai_usage",
    params(
        ("id" = i64, Path),
        (
            "JOB-TOKEN" = String,
            Header,
            description = "The AI job token"
        )
    ),
    request_body = Object,
    responses(
        (
            status = 204,
            description = "Stored: `{model?, context_tokens?, context_window?, limits?}`"
        ),
        (status = 400, description = "Invalid input"),
        (
            status = 403,
            description = "Not this job's live AI job token"
        )
    )
);
endpoint!(
    runner_ai_attachment,
    get,
    "/api/v1/runner/jobs/{id}/ai_attachments/{file_id}",
    params(
        ("id" = i64, Path),
        ("file_id" = i64, Path),
        ("JOB-TOKEN" = String, Header, description = "The AI job token")
    ),
    responses(
        (
            status = 200,
            content_type = "application/octet-stream",
            body = Vec<u8>,
            description = "A file attached to the job's chat"
        ),
        (status = 403, description = "Not this job's live AI job token"),
        (status = 404, description = "Not a file of the job's chat")
    )
);

#[derive(OpenApi)]
#[openapi(
    paths(
        project_ai_settings,
        update_project_ai_settings,
        create_ai_task,
        ai_tasks,
        ai_task,
        ai_task_log,
        cancel_ai_task,
        retry_ai_task,
        ai_chats,
        ai_chat_options,
        update_ai_chat,
        delete_ai_chat,
        create_ai_preview,
        create_ai_chat,
        ai_chat,
        send_ai_chat_message,
        admin_ai_settings,
        update_admin_ai_settings,
        admin_ai_usage,
        runner_ai_result,
        runner_ai_usage,
        runner_ai_attachment
    ),
    components(schemas(
        AiSettings,
        ProjectAiSettings,
        UpdateProjectAiSettings,
        CreateAiTask,
        AiTaskLink,
        AiUser,
        AiTask,
        AiChat,
        AiChatJob,
        AiChatPipeline,
        AiChatAttachment,
        AiChatOptions,
        AiPlanLimits,
        AiPlanWindow,
        AiChatTurn,
        AiChatDetail,
        SendAiChatMessage,
        AiPageNote,
        AiPageRect,
        UpdateAiChat,
        AiPreview,
        AiUsageRow,
        AiRunner,
        AiUsage,
        AiResultUsage,
        AiResultPushed,
        AiResult,
        AiResultApplied
    ))
)]
pub struct AiApi;

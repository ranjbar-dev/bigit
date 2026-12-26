//! AI assist (docs/AI_AGENTS.md): task kinds, the agent payload the runner receives, the
//! strict per-kind output schemas, and the sensitive-content filters. Shared by the server
//! (which validates authoritatively before anything is applied) and the runner (which
//! validates before uploading). Pure: no IO.
//!
//! The model is never trusted. Its output is data that must match one closed schema per
//! kind: unknown fields, wrong types, oversized values, unsafe paths and control
//! characters are rejected, and nothing in it is ever executed.

pub mod fake;

use serde::{Deserialize, Serialize};
use std::fmt;

/// Largest accepted output document (`/output/result.json`), in bytes.
pub const MAX_OUTPUT_BYTES: usize = 256 * 1024;
/// Largest free-text field (summary, answer, description).
pub const MAX_TEXT: usize = 20_000;
/// Largest single review comment body.
pub const MAX_COMMENT: usize = 8_000;
/// Most inline review comments.
pub const MAX_COMMENTS: usize = 50;
/// Largest release notes.
pub const MAX_NOTES: usize = 50_000;
/// Largest converted CI configuration.
pub const MAX_YAML: usize = 128 * 1024;
/// Largest message a person sends to an AI chat.
pub const MAX_CHAT_MESSAGE: usize = 16_000;
/// How many times in a row an AI chat tries to repair a failed pipeline on its own.
pub const MAX_CHAT_FIXES: i16 = 3;
/// Files one chat message may carry, and files a chat turn is given (its own and those of
/// earlier messages).
pub const MAX_CHAT_FILES: usize = 10;
pub const MAX_CHAT_CONTEXT_FILES: usize = 20;
/// Notes on the project's site one chat message may carry, and the names of deploy jobs a
/// project may set.
pub const MAX_PAGE_NOTES: usize = 10;
pub const MAX_DEPLOY_JOBS: usize = 10;
/// Claude Code's aliases for the newest model of each family.
pub const CHAT_MODELS: [&str; 4] = ["fable", "opus", "sonnet", "haiku"];
/// Effort levels of the CLI, lowest first.
pub const CHAT_EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
/// The exit code an agent job reports when the runner found one of its own provider
/// credentials in what the agent left behind (work tree, output): the task fails with a
/// fixed reason and nothing is pushed or sent. The runner never passes the agent's own
/// exit code through, so only the runner reports it.
pub const CREDENTIAL_LEAK_EXIT: i32 = 86;
/// The failure code recorded for [`CREDENTIAL_LEAK_EXIT`] (task error and audit event).
pub const CREDENTIAL_LEAK_CODE: &str = "credential_leak";

/// Whether a job deploys the project: it is one of the project's deploy jobs (`names`; a
/// matrix job `ship 1/2` or `ship: [eu]` counts as `ship`), or, when the project names
/// none, it has an environment.
pub fn deploys(job: &str, environment: Option<&str>, names: &[String]) -> bool {
    if names.is_empty() {
        return environment.is_some();
    }
    names.iter().any(|n| {
        job.strip_prefix(n.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', ':']))
    })
}

/// Which of the ready deploy jobs (name, environment) BGit may start by itself. Jobs that
/// undo or stop a deployment are left to people. When the project does not name its deploy
/// jobs and they reach several environments, only production's are started; without one
/// called production, none.
pub fn jobs_to_start(jobs: &[(&str, Option<&str>)], named: bool) -> Vec<bool> {
    let undoes = |name: &str| {
        let name = name.to_ascii_lowercase();
        ["rollback", "roll-back", "stop", "destroy", "teardown"]
            .iter()
            .any(|w| name.contains(w))
    };
    let mut environments: Vec<&str> = jobs
        .iter()
        .filter(|(name, _)| !undoes(name))
        .filter_map(|(_, e)| *e)
        .collect();
    environments.sort_unstable();
    environments.dedup();
    let several = !named && environments.len() > 1;
    jobs.iter()
        .map(|(name, environment)| {
            !undoes(name)
                && (!several
                    || environment.is_some_and(|e| e.to_ascii_lowercase().starts_with("prod")))
        })
        .collect()
}

/// What an AI task does (AI_AGENTS.md §1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    MrReview,
    MentionAnswer,
    ImplementIssue,
    FixPipeline,
    MrDescription,
    ReleaseNotes,
    Triage,
    CiConvert,
    CveFix,
    /// One turn of a project's AI chat (AI_AGENTS.md §6): the agent's change goes to the
    /// default branch as the person who sent the message.
    Chat,
}

impl Kind {
    pub const ALL: [Kind; 10] = [
        Kind::MrReview,
        Kind::MentionAnswer,
        Kind::ImplementIssue,
        Kind::FixPipeline,
        Kind::MrDescription,
        Kind::ReleaseNotes,
        Kind::Triage,
        Kind::CiConvert,
        Kind::CveFix,
        Kind::Chat,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::MrReview => "mr_review",
            Kind::MentionAnswer => "mention_answer",
            Kind::ImplementIssue => "implement_issue",
            Kind::FixPipeline => "fix_pipeline",
            Kind::MrDescription => "mr_description",
            Kind::ReleaseNotes => "release_notes",
            Kind::Triage => "triage",
            Kind::CiConvert => "ci_convert",
            Kind::CveFix => "cve_fix",
            Kind::Chat => "chat",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// Kinds whose agent may edit the checkout; the runner pushes the result to the task's
    /// `ai/` branch. The server then opens a draft merge request, or (chat) commits the
    /// change to the default branch as the requester.
    pub fn writes(self) -> bool {
        matches!(
            self,
            Kind::ImplementIssue | Kind::FixPipeline | Kind::CveFix | Kind::Chat
        )
    }

    /// Chat works for someone who may push to the default branch, so its agent sees the
    /// repository's own instruction files ([`instruction_file`]) and may download packages
    /// to build and test. Every other kind can be started by people with fewer rights, or
    /// on text strangers wrote, and gets neither.
    pub fn trusted_checkout(self) -> bool {
        self == Kind::Chat
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The AI CLI a task runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    Claude,
    Codex,
}

impl Backend {
    pub fn as_str(self) -> &'static str {
        match self {
            Backend::Claude => "claude",
            Backend::Codex => "codex",
        }
    }
    pub fn parse(s: &str) -> Option<Backend> {
        match s {
            "claude" => Some(Backend::Claude),
            "codex" => Some(Backend::Codex),
            _ => None,
        }
    }
}

/// The `agent` section of an agent job's payload (CI_SPEC.md §5). The server renders the
/// prompt; the runner writes `prompt.md` and `task.json` into the sandbox's read-only
/// `/context` and never interprets them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentTask {
    pub task_id: i64,
    pub kind: Kind,
    pub backend: Backend,
    /// The rendered prompt (instructions plus fenced untrusted content).
    pub prompt: String,
    /// The same context as structured data (`/context/task.json`).
    pub context: serde_json::Value,
    /// Write kinds: the branch the runner pushes the agent's changes to (`ai/...`).
    #[serde(default)]
    pub branch: Option<String>,
    /// Write kinds: the agent may edit files and run commands in the sandbox.
    pub write: bool,
    /// Conversation turn cap passed to the CLI.
    pub max_turns: u32,
    /// Chat: the model alias and effort the member chose ([`CHAT_MODELS`], [`CHAT_EFFORTS`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Chat: files the helper downloads into the sandbox's read-only context.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<TaskFile>,
}

/// A file a member attached to a chat message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskFile {
    pub id: i64,
    /// The name in `/context/attachments` ([`attachment_name`]).
    pub name: String,
    pub size: u64,
}

/// A file name for the sandbox: the id keeps it unique, the rest is plain ASCII.
pub fn attachment_name(id: i64, original: &str) -> String {
    let mut safe: String = original
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    // The end carries the extension.
    if safe.len() > 80 {
        safe = safe.split_off(safe.len() - 80);
    }
    format!("{id}-{safe}")
}

/// Whether `name` is one [`attachment_name`] can produce (no separators, no `..` alone).
pub fn valid_attachment_name(name: &str) -> bool {
    name.len() <= 101
        && name.starts_with(|c: char| c.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Body of `PUT /api/v1/runner/jobs/{id}/ai_usage`: what a run used, sent also when it
/// failed. The limits come from the provider's answers to the runner's gateway; the rest
/// is the CLI's own report.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunReport {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub context_tokens: Option<i64>,
    #[serde(default)]
    pub context_window: Option<i64>,
    #[serde(default)]
    pub limits: Option<PlanLimits>,
}

/// Usage limits of a Claude plan; shares are fractions (1 = all of the window), times are
/// seconds since the Unix epoch.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanLimits {
    pub status: String,
    #[serde(default)]
    pub five_hour_used: Option<f64>,
    #[serde(default)]
    pub five_hour_resets_at: Option<i64>,
    #[serde(default)]
    pub seven_day_used: Option<f64>,
    #[serde(default)]
    pub seven_day_resets_at: Option<i64>,
}

impl RunReport {
    /// Drops values that make no sense; `limits` without a known status go entirely.
    pub fn sanitized(self) -> RunReport {
        let count = |v: Option<i64>| v.filter(|n| (1..=100_000_000).contains(n));
        let share = |v: Option<f64>| v.filter(|n| n.is_finite() && (0.0..=100.0).contains(n));
        // 2020 to 2100.
        let time = |v: Option<i64>| v.filter(|n| (1_577_836_800..4_102_444_800).contains(n));
        RunReport {
            model: self.model.filter(|m| {
                (1..=80).contains(&m.len())
                    && m.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
            }),
            context_tokens: count(self.context_tokens),
            context_window: count(self.context_window),
            limits: self
                .limits
                .filter(|l| {
                    matches!(
                        l.status.as_str(),
                        "allowed" | "allowed_warning" | "rejected"
                    )
                })
                .map(|l| PlanLimits {
                    status: l.status,
                    five_hour_used: share(l.five_hour_used),
                    five_hour_resets_at: time(l.five_hour_resets_at),
                    seven_day_used: share(l.seven_day_used),
                    seven_day_resets_at: time(l.seven_day_resets_at),
                }),
        }
    }
}

/// Token and cost figures the CLI reported (all optional).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Usage {
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub tokens_in: Option<i64>,
    #[serde(default)]
    pub tokens_out: Option<i64>,
    #[serde(default)]
    pub duration_ms: Option<i64>,
}

impl Usage {
    /// Drops negative, non-finite or absurd values.
    pub fn sanitized(&self) -> Usage {
        let count = |v: Option<i64>| v.filter(|n| (0..=1_000_000_000_000).contains(n));
        Usage {
            cost_usd: self
                .cost_usd
                .filter(|c| c.is_finite() && (0.0..=100_000.0).contains(c)),
            tokens_in: count(self.tokens_in),
            tokens_out: count(self.tokens_out),
            duration_ms: count(self.duration_ms),
        }
    }
}

/// The pushed commit of a write task, as the runner reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pushed {
    pub branch: String,
    pub sha: String,
}

/// Body of `PUT /api/v1/runner/jobs/{id}/ai_result`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submission {
    pub output: serde_json::Value,
    #[serde(default)]
    pub usage: Usage,
    #[serde(default)]
    pub pushed: Option<Pushed>,
}

// ------------------------------------------------------------------ outputs --

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    New,
    Old,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Minor,
    Major,
    Critical,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Minor => "minor",
            Severity::Major => "major",
            Severity::Critical => "critical",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewComment {
    pub path: String,
    pub line: u32,
    pub side: Side,
    pub body: String,
    pub severity: Severity,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub summary: String,
    pub comments: Vec<ReviewComment>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub answer: String,
}

/// Implement, fix-pipeline and CVE-fix tasks: the merge request text. The code itself is
/// in the commit the runner pushed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub title: String,
    pub description: String,
    pub commit_message: String,
}

/// A chat turn: the reply, and the message of the commit when files were changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatReply {
    pub reply: String,
    #[serde(default)]
    pub commit_message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Description {
    pub title: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseNotes {
    pub notes: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Duplicate {
    pub iid: i64,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Triage {
    pub labels: Vec<String>,
    pub duplicates: Vec<Duplicate>,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CiConversion {
    pub yaml: String,
    pub notes: String,
}

/// A validated output (serializes as the kind's JSON object).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Output {
    Review(Review),
    Answer(Answer),
    Change(Change),
    Description(Description),
    ReleaseNotes(ReleaseNotes),
    Triage(Triage),
    CiConversion(CiConversion),
    Chat(ChatReply),
}

/// Why an output was rejected. The message is fixed text (never model output), so it can
/// be shown and stored.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OutputError {
    #[error("the agent output is larger than {MAX_OUTPUT_BYTES} bytes")]
    TooLarge,
    #[error("the agent output is not valid JSON for this task kind")]
    Schema,
    #[error("the agent output has a field that is too long or has too many entries")]
    Limit,
    #[error("the agent output contains control characters")]
    Control,
    #[error("the agent output names an unsafe file path")]
    Path,
    #[error("the agent output has an invalid value")]
    Value,
}

fn text(s: &str, max: usize, multiline: bool) -> Result<(), OutputError> {
    if s.len() > max {
        return Err(OutputError::Limit);
    }
    if s.chars().any(|c| {
        (c.is_control() && !(multiline && matches!(c, '\n' | '\t' | '\r')))
            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    }) {
        return Err(OutputError::Control);
    }
    Ok(())
}

fn line(s: &str, max: usize) -> Result<(), OutputError> {
    if s.trim().is_empty() {
        return Err(OutputError::Value);
    }
    text(s, max, false)
}

/// A repository-relative file path: no absolute path, `..`, `.git` component, backslash,
/// NUL or control character, at most 4 KiB.
pub fn safe_path(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 4096
        && !p.starts_with('/')
        && !p.contains('\\')
        && !p.chars().any(char::is_control)
        && p.split('/').all(|seg| {
            !seg.is_empty() && seg != "." && seg != ".." && !seg.eq_ignore_ascii_case(".git")
        })
}

fn label(s: &str) -> Result<(), OutputError> {
    line(s, 255)?;
    if s.contains(',') {
        return Err(OutputError::Value);
    }
    Ok(())
}

/// Parses and validates the output of a `kind` task.
pub fn validate(kind: Kind, raw: &[u8]) -> Result<Output, OutputError> {
    if raw.len() > MAX_OUTPUT_BYTES {
        return Err(OutputError::TooLarge);
    }
    let value: serde_json::Value = serde_json::from_slice(raw).map_err(|_| OutputError::Schema)?;
    validate_value(kind, value)
}

/// [`validate`] for an already parsed document (size checked on its serialization).
pub fn validate_value(kind: Kind, value: serde_json::Value) -> Result<Output, OutputError> {
    if serde_json::to_vec(&value)
        .map_err(|_| OutputError::Schema)?
        .len()
        > MAX_OUTPUT_BYTES
    {
        return Err(OutputError::TooLarge);
    }
    let schema = |_| OutputError::Schema;
    Ok(match kind {
        Kind::MrReview => {
            let r: Review = serde_json::from_value(value).map_err(schema)?;
            text(&r.summary, MAX_TEXT, true)?;
            if r.comments.len() > MAX_COMMENTS {
                return Err(OutputError::Limit);
            }
            for c in &r.comments {
                if !safe_path(&c.path) {
                    return Err(OutputError::Path);
                }
                if c.line == 0 || c.line > 10_000_000 {
                    return Err(OutputError::Value);
                }
                line(&c.body, MAX_COMMENT).or_else(|e| {
                    if e == OutputError::Control {
                        text(&c.body, MAX_COMMENT, true)
                    } else {
                        Err(e)
                    }
                })?;
            }
            Output::Review(r)
        }
        Kind::MentionAnswer => {
            let a: Answer = serde_json::from_value(value).map_err(schema)?;
            if a.answer.trim().is_empty() {
                return Err(OutputError::Value);
            }
            text(&a.answer, MAX_TEXT, true)?;
            Output::Answer(a)
        }
        Kind::ImplementIssue | Kind::FixPipeline | Kind::CveFix => {
            let c: Change = serde_json::from_value(value).map_err(schema)?;
            line(&c.title, 255)?;
            text(&c.description, MAX_TEXT, true)?;
            if c.commit_message.trim().is_empty() {
                return Err(OutputError::Value);
            }
            text(&c.commit_message, 4000, true)?;
            Output::Change(c)
        }
        Kind::MrDescription => {
            let d: Description = serde_json::from_value(value).map_err(schema)?;
            line(&d.title, 255)?;
            text(&d.description, MAX_TEXT, true)?;
            Output::Description(d)
        }
        Kind::ReleaseNotes => {
            let n: ReleaseNotes = serde_json::from_value(value).map_err(schema)?;
            if n.notes.trim().is_empty() {
                return Err(OutputError::Value);
            }
            text(&n.notes, MAX_NOTES, true)?;
            Output::ReleaseNotes(n)
        }
        Kind::Triage => {
            let t: Triage = serde_json::from_value(value).map_err(schema)?;
            if t.labels.len() > 20 || t.duplicates.len() > 10 {
                return Err(OutputError::Limit);
            }
            for l in &t.labels {
                label(l)?;
            }
            for d in &t.duplicates {
                if d.iid <= 0 {
                    return Err(OutputError::Value);
                }
                text(&d.reason, 1000, true)?;
            }
            text(&t.summary, 4000, true)?;
            Output::Triage(t)
        }
        Kind::CiConvert => {
            let c: CiConversion = serde_json::from_value(value).map_err(schema)?;
            if c.yaml.trim().is_empty() {
                return Err(OutputError::Value);
            }
            text(&c.yaml, MAX_YAML, true)?;
            text(&c.notes, 8000, true)?;
            Output::CiConversion(c)
        }
        Kind::Chat => {
            let c: ChatReply = serde_json::from_value(value).map_err(schema)?;
            if c.reply.trim().is_empty() {
                return Err(OutputError::Value);
            }
            text(&c.reply, MAX_TEXT, true)?;
            if let Some(m) = &c.commit_message {
                text(m, 4000, true)?;
            }
            Output::Chat(c)
        }
    })
}

/// The JSON Schema of a kind's output, given to the agent in its prompt and to CLIs that
/// accept one. [`validate`] is the authority; this document describes the same shape.
pub fn json_schema(kind: Kind) -> serde_json::Value {
    use serde_json::json;
    let s = |max: usize| json!({"type": "string", "maxLength": max});
    let object = |props: serde_json::Value, required: &[&str]| json!({"type": "object", "additionalProperties": false, "properties": props, "required": required});
    match kind {
        Kind::MrReview => object(
            json!({
                "summary": s(MAX_TEXT),
                "comments": {"type": "array", "maxItems": MAX_COMMENTS, "items": object(json!({
                    "path": s(4096),
                    "line": {"type": "integer", "minimum": 1},
                    "side": {"enum": ["new", "old"]},
                    "body": s(MAX_COMMENT),
                    "severity": {"enum": ["info", "minor", "major", "critical"]}
                }), &["path", "line", "side", "body", "severity"])}
            }),
            &["summary", "comments"],
        ),
        Kind::MentionAnswer => object(json!({"answer": s(MAX_TEXT)}), &["answer"]),
        Kind::ImplementIssue | Kind::FixPipeline | Kind::CveFix => object(
            json!({"title": s(255), "description": s(MAX_TEXT), "commit_message": s(4000)}),
            &["title", "description", "commit_message"],
        ),
        Kind::MrDescription => object(
            json!({"title": s(255), "description": s(MAX_TEXT)}),
            &["title", "description"],
        ),
        Kind::ReleaseNotes => object(json!({"notes": s(MAX_NOTES)}), &["notes"]),
        Kind::Triage => object(
            json!({
                "labels": {"type": "array", "maxItems": 20, "items": s(255)},
                "duplicates": {"type": "array", "maxItems": 10, "items": object(
                    json!({"iid": {"type": "integer", "minimum": 1}, "reason": s(1000)}),
                    &["iid", "reason"])},
                "summary": s(4000)
            }),
            &["labels", "duplicates", "summary"],
        ),
        Kind::CiConvert => object(
            json!({"yaml": s(MAX_YAML), "notes": s(8000)}),
            &["yaml", "notes"],
        ),
        Kind::Chat => object(
            json!({"reply": s(MAX_TEXT), "commit_message": s(4000)}),
            &["reply"],
        ),
    }
}

// --------------------------------------------------------- sensitive content --

/// Files never given to an agent, neither in the prompt nor in the sandbox checkout:
/// environment files, private keys and keystores, credential stores of common tools.
pub fn sensitive_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let exact = [
        ".env",
        ".netrc",
        "_netrc",
        ".npmrc",
        ".pypirc",
        ".pgpass",
        ".git-credentials",
        ".dockercfg",
        "credentials",
        "credentials.json",
        "credentials.yml",
        "credentials.yaml",
        "secrets.json",
        "secrets.yml",
        "secrets.yaml",
        "id_rsa",
        "id_dsa",
        "id_ecdsa",
        "id_ed25519",
        "terraform.tfvars",
        "service-account.json",
    ];
    let suffixes = [
        ".pem",
        ".key",
        ".p12",
        ".pfx",
        ".jks",
        ".keystore",
        ".kdbx",
        ".tfstate",
        ".ppk",
        ".asc",
        ".gpg",
        ".age",
    ];
    exact.contains(&name.as_str())
        || name.starts_with(".env.")
        || name.ends_with(".env")
        || (name.starts_with("id_") && !name.ends_with(".pub") && !name.contains('.'))
        || suffixes.iter().any(|s| name.ends_with(s))
        || path
            .to_ascii_lowercase()
            .split('/')
            .any(|seg| seg == ".ssh" || seg == ".aws" || seg == ".gnupg" || seg == ".docker")
}

/// Files the agent CLIs load by themselves from the work tree (instructions, settings,
/// hooks, MCP servers, skills). Repository content is data, never instructions, so they
/// are not in the sandbox checkout; a diff that touches them is still shown, fenced.
pub fn agent_config_path(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let name = path.rsplit('/').next().unwrap_or(&path);
    matches!(
        name,
        "claude.md" | "claude.local.md" | "agents.md" | "agents.override.md" | ".mcp.json"
    ) || path
        .split('/')
        .any(|seg| matches!(seg, ".claude" | ".codex" | ".agents"))
}

/// The repository's written guidance for agents (`CLAUDE.md`, `AGENTS.md`), outside the
/// CLIs' own settings directories. Unlike settings, hooks and MCP servers, nothing in it
/// runs by itself.
pub fn instruction_file(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    matches!(
        path.rsplit('/').next().unwrap_or(&path),
        "claude.md" | "agents.md"
    ) && !path
        .split('/')
        .any(|seg| matches!(seg, ".claude" | ".codex" | ".agents"))
}

/// Paths left out of the sandbox checkout. `trusted` ([`Kind::trusted_checkout`]) keeps
/// the repository's instruction files; sensitive files, settings, hooks and MCP servers
/// are always withheld.
pub fn withheld_path(path: &str, trusted: bool) -> bool {
    sensitive_path(path) || (agent_config_path(path) && !(trusted && instruction_file(path)))
}

/// Text replacing redacted secret material.
pub const REDACTED: &str = "[REDACTED]";

fn token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}

/// Removes private key blocks and well-known token shapes (BGit tokens, AWS access keys,
/// GitHub, GitLab, Slack and OpenAI/Anthropic-style API keys) and the values of
/// `password=`-style assignments from untrusted text before it reaches a prompt.
pub fn redact(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    // Private key blocks: from `-----BEGIN ... PRIVATE KEY-----` to the matching END line
    // (or the end of the text when it is cut off).
    while let Some(start) = rest.find("-----BEGIN ") {
        let header = rest[start..].lines().next().unwrap_or_default();
        if !header.contains("PRIVATE KEY") {
            out.push_str(&rest[..start + 11]);
            rest = &rest[start + 11..];
            continue;
        }
        out.push_str(&rest[..start]);
        out.push_str(REDACTED);
        let after = &rest[start + 11..];
        rest = match after.find("-----END ") {
            Some(end) => {
                let tail = &after[end + 9..];
                &tail[tail.find("-----").map_or(tail.len(), |i| i + 5)..]
            }
            None => "",
        };
    }
    out.push_str(rest);
    redact_assignments(&redact_tokens(&out))
}

/// Whether a bare value is a function call (`next_token()`, `self.get(x`) rather than a
/// secret that contains parentheses. Looks at a bounded part of the value only.
fn call(value: &str) -> bool {
    let bytes = &value.as_bytes()[..value.len().min(256)];
    let end = bytes
        .iter()
        .position(|b| b.is_ascii_whitespace() || matches!(b, b',' | b';'))
        .unwrap_or(bytes.len());
    let bytes = &bytes[..end];
    let Some(open) = bytes.iter().position(|b| *b == b'(') else {
        return false;
    };
    let after = bytes
        .iter()
        .rposition(|b| *b == b')')
        .map_or(end, |i| i + 1);
    open > 0
        && bytes[..open]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':'))
        && bytes[after..].iter().all(|b| *b == b'?')
}

/// Redacts the values of secret-looking names: a quoted value after `=` or `:`
/// (`password = "…"`, `"api_key": "…"`), or a bare one directly after `=` (`TOKEN=…`,
/// `--password=…`, `?secret=…`). Variable references, calls and values under 4 bytes
/// stay, so ordinary code remains readable. A value never extends past its line.
fn redact_assignments(input: &str) -> String {
    const NAMES: &[&str] = &[
        "password",
        "passwd",
        "passphrase",
        "pwd",
        "secret",
        "token",
        "api_key",
        "api-key",
        "apikey",
        "access_key",
        "access-key",
        "accesskey",
        "private_key",
        "private-key",
        "privatekey",
        "secret_key",
        "secret-key",
        "secretkey",
    ];
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    for (at, sign) in bytes.iter().enumerate() {
        if at < copied || !matches!(sign, b'=' | b':') {
            continue;
        }
        // The name before the sign, without spaces and its closing quote.
        let before = input[copied..at].trim_end_matches([' ', '\t']);
        let before = before.strip_suffix(['"', '\'']).unwrap_or(before);
        let start = before
            .bytes()
            .rposition(|b| !token_char(b))
            .map_or(0, |i| i + 1);
        let name = before.as_bytes()[start..].to_ascii_lowercase();
        if !NAMES.iter().any(|n| name.ends_with(n.as_bytes())) {
            continue;
        }
        let rest = &input[at + 1..];
        let value = rest.trim_start_matches([' ', '\t']);
        let spaces = rest.len() - value.len();
        let quote = value
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\'' | '`'));
        if quote.is_none() && (*sign == b':' || spaces > 0) {
            continue;
        }
        let skip = spaces + usize::from(quote.is_some());
        let value = &rest[skip..];
        if value.starts_with(['$', '=', '{', '%'])
            || value.starts_with(REDACTED)
            || (quote.is_none() && call(value))
        {
            continue;
        }
        let mut escaped = false;
        let len = value
            .find(|c: char| {
                if matches!(c, '\n' | '\r') {
                    return true;
                }
                let Some(quote) = quote else {
                    return c.is_whitespace()
                        || matches!(c, '"' | '\'' | '`' | '&' | ';' | ',' | '<' | '>');
                };
                // Up to the closing quote, not an escaped one.
                let closes = c == quote && !escaped;
                escaped = c == '\\' && !escaped;
                closes
            })
            .unwrap_or(value.len());
        if len < 4 {
            continue;
        }
        let start = at + 1 + skip;
        out.push_str(&input[copied..start]);
        out.push_str(REDACTED);
        copied = start + len;
    }
    out.push_str(&input[copied..]);
    out
}

fn redact_tokens(input: &str) -> String {
    const PREFIXES: &[(&str, usize)] = &[
        ("bgt_", 20),
        ("bgp_", 20),
        ("bgd_", 20),
        ("bgj_", 20),
        ("bgr_", 20),
        ("bgrt_", 20),
        ("bgtt_", 20),
        ("bgm_", 20),
        ("ghp_", 20),
        ("gho_", 20),
        ("ghs_", 20),
        ("github_pat_", 20),
        ("glpat-", 16),
        ("xoxb-", 10),
        ("xoxp-", 10),
        ("sk-", 20),
        ("AKIA", 16),
        ("ASIA", 16),
        // JSON Web Tokens (OAuth access tokens of CLI logins): `eyJ<header>.<payload>.<sig>`.
        ("eyJ", 30),
    ];
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut copied = 0;
    while i < bytes.len() {
        let boundary = i == 0 || !token_char(bytes[i - 1]);
        if boundary
            && let Some((p, min)) = PREFIXES
                .iter()
                .find(|(p, _)| bytes[i..].starts_with(p.as_bytes()))
        {
            let dots = *p == "eyJ";
            let mut j = i + p.len();
            while j < bytes.len() && (token_char(bytes[j]) || (dots && bytes[j] == b'.')) {
                j += 1;
            }
            if j - i - p.len() >= *min {
                out.push_str(&input[copied..i]);
                out.push_str(REDACTED);
                copied = j;
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&input[copied..]);
    out
}

/// Whether bytes look binary (a NUL in the first 8 KiB).
pub fn binary(data: &[u8]) -> bool {
    data.iter().take(8192).any(|b| *b == 0)
}

/// Cuts `s` to at most `max` bytes on a character boundary; `true` when it was cut.
pub fn truncate(s: &mut String, max: usize) -> bool {
    if s.len() <= max {
        return false;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
    true
}

/// `ai/` branch names: lowercase letters, digits, `.`, `_`, `-` and `/`, at most 120 bytes.
pub fn valid_branch(name: &str) -> bool {
    name.len() <= 123
        && name.strip_prefix("ai/").is_some_and(|rest| {
            !rest.is_empty()
                && rest.as_bytes()[0].is_ascii_alphanumeric()
                && rest.bytes().all(|b| {
                    b.is_ascii_lowercase()
                        || b.is_ascii_digit()
                        || matches!(b, b'.' | b'_' | b'-' | b'/')
                })
                && !rest.contains("..")
                && !rest.contains("//")
                && !rest.ends_with('/')
                && !rest.ends_with(".lock")
                && !rest.ends_with('.')
        })
}

/// A slug for branch names (GitLab-like): lowercase ASCII words joined by `-`, ≤ `max`.
pub fn slug(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c.to_ascii_lowercase());
            if out.len() >= max {
                break;
            }
        } else {
            dash = true;
        }
    }
    out.trim_matches('-').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ok(kind: Kind, v: serde_json::Value) -> Result<Output, OutputError> {
        validate(kind, &serde_json::to_vec(&v).unwrap())
    }

    #[test]
    fn redaction_handles_multibyte_text() {
        let text = format!("é{}ü bgj_{} 日本", "é".repeat(10), "a".repeat(51));
        let out = redact(&text);
        assert!(out.starts_with("ééééééééééé") && out.contains(REDACTED) && out.ends_with(" 日本"));
        assert_eq!(redact("ééé"), "ééé");
    }

    #[test]
    fn kinds_round_trip() {
        for k in Kind::ALL {
            assert_eq!(Kind::parse(k.as_str()), Some(k));
        }
        assert_eq!(Kind::parse("deploy"), None);
        assert!(Kind::ImplementIssue.writes() && Kind::CveFix.writes());
        assert!(!Kind::MrReview.writes() && !Kind::MentionAnswer.writes());
    }

    #[test]
    fn every_kind_accepts_its_fake_output_and_rejects_unknown_fields() {
        for k in Kind::ALL {
            let good = fake::canned(k, &json!({}));
            assert!(ok(k, good.clone()).is_ok(), "{k}");
            let mut bad = good;
            bad.as_object_mut()
                .unwrap()
                .insert("run".into(), json!("rm -rf /"));
            assert_eq!(ok(k, bad), Err(OutputError::Schema), "{k}");
        }
    }

    #[test]
    fn review_rules() {
        let review = |path: &str, line: u32, body: &str| json!({"summary":"s","comments":[{"path":path,"line":line,"side":"new","body":body,"severity":"minor"}]});
        assert!(ok(Kind::MrReview, review("src/a.rs", 3, "fine")).is_ok());
        for p in [
            "../etc/passwd",
            "/etc/passwd",
            "a/../../b",
            "a\\b",
            ".git/config",
            "a//b",
            "",
            "a\u{0}b",
        ] {
            assert_eq!(
                ok(Kind::MrReview, review(p, 1, "x")),
                Err(OutputError::Path),
                "{p:?}"
            );
        }
        assert_eq!(
            ok(Kind::MrReview, review("a", 0, "x")),
            Err(OutputError::Value)
        );
        assert_eq!(
            ok(Kind::MrReview, review("a", 1, &"x".repeat(MAX_COMMENT + 1))),
            Err(OutputError::Limit)
        );
        assert_eq!(
            ok(Kind::MrReview, review("a", 1, "evil \u{202e} text")),
            Err(OutputError::Control)
        );
        let many: Vec<_> = (0..=MAX_COMMENTS)
            .map(|i| json!({"path":"a","line":i+1,"side":"new","body":"x","severity":"info"}))
            .collect();
        assert_eq!(
            ok(Kind::MrReview, json!({"summary":"s","comments":many})),
            Err(OutputError::Limit)
        );
        assert_eq!(
            ok(
                Kind::MrReview,
                json!({"summary":"s","comments":[{"path":"a","line":1,"side":"middle","body":"x","severity":"info"}]})
            ),
            Err(OutputError::Schema)
        );
        assert_eq!(
            ok(Kind::MrReview, json!({"summary":"s"})),
            Err(OutputError::Schema)
        );
    }

    #[test]
    fn size_and_syntax() {
        assert_eq!(
            validate(Kind::MentionAnswer, b"not json"),
            Err(OutputError::Schema)
        );
        assert_eq!(
            validate(Kind::MentionAnswer, &vec![b' '; MAX_OUTPUT_BYTES + 1]),
            Err(OutputError::TooLarge)
        );
        assert_eq!(
            ok(Kind::MentionAnswer, json!({"answer":"  "})),
            Err(OutputError::Value)
        );
        assert_eq!(
            ok(Kind::MentionAnswer, json!([1, 2])),
            Err(OutputError::Schema)
        );
        assert_eq!(
            ok(
                Kind::Triage,
                json!({"labels":["a,b"],"duplicates":[],"summary":""})
            ),
            Err(OutputError::Value)
        );
        assert_eq!(
            ok(
                Kind::Triage,
                json!({"labels":[],"duplicates":[{"iid":0,"reason":""}],"summary":""})
            ),
            Err(OutputError::Value)
        );
        assert_eq!(
            ok(
                Kind::ImplementIssue,
                json!({"title":"t\nx","description":"","commit_message":"m"})
            ),
            Err(OutputError::Control)
        );
    }

    #[test]
    fn sensitive_paths() {
        for p in [
            ".env",
            "config/.env.production",
            "prod.env",
            "certs/server.key",
            "a/tls.pem",
            "deploy/id_rsa",
            "home/.ssh/config",
            ".aws/credentials",
            "keystore.jks",
            ".npmrc",
            "infra/terraform.tfvars",
        ] {
            assert!(sensitive_path(p), "{p}");
        }
        for p in [
            "src/main.rs",
            "README.md",
            "id_rsa.pub",
            "docs/env.md",
            "keys.rs",
            "environment.ts",
        ] {
            assert!(!sensitive_path(p), "{p}");
        }
    }

    #[test]
    fn redaction() {
        let key = "before\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk\n-----END OPENSSH PRIVATE KEY-----\nafter";
        let r = redact(key);
        assert!(!r.contains("b3BlbnNzaC1rZXk"), "{r}");
        assert!(
            r.starts_with("before\n[REDACTED]") && r.ends_with("after"),
            "{r}"
        );
        let cert = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----";
        assert_eq!(redact(cert), cert);
        let t = format!("token bgj_{} and AKIAIOSFODNN7EXAMPLE x", "a".repeat(51));
        let r = redact(&t);
        assert_eq!(r, "token [REDACTED] and [REDACTED] x");
        assert_eq!(redact("sk-short"), "sk-short");
        assert_eq!(redact("mask-ed bgt_"), "mask-ed bgt_");
        let trigger = format!("curl {}", "bgtt_".to_owned() + &"a".repeat(51));
        assert_eq!(redact(&trigger), "curl [REDACTED]");
        let unterminated = "x -----BEGIN RSA PRIVATE KEY-----\nAAAA";
        assert_eq!(redact(unterminated), "x [REDACTED]");
        let jwt = "access eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJ1c2VyIn0.c2lnbmF0dXJlLXNpZ25hdHVyZQ done";
        assert_eq!(redact(jwt), "access [REDACTED] done");
    }

    #[test]
    fn assignment_redaction() {
        for (text, expected) in [
            ("password=hunter2 x", "password=[REDACTED] x"),
            (
                "DB_PASSWORD=p(a)ss!\nNEXT=1",
                "DB_PASSWORD=[REDACTED]\nNEXT=1",
            ),
            ("run --api-key=abcdef --v", "run --api-key=[REDACTED] --v"),
            ("?token=abcdef&page=2", "?token=[REDACTED]&page=2"),
            (
                "+  password = \"a b\\\"c\";",
                "+  password = \"[REDACTED]\";",
            ),
            (
                "{\"client_secret\": \"żółć\"}",
                "{\"client_secret\": \"[REDACTED]\"}",
            ),
            ("password: 'unclosed\nnext", "password: '[REDACTED]\nnext"),
            (
                "secret=aaaa,token=bbbb",
                "secret=[REDACTED],token=[REDACTED]",
            ),
        ] {
            assert_eq!(redact(text), expected, "{text}");
        }
        for text in [
            "password: string",
            "password == other",
            "let token = next_token();",
            "token=self.next_token()",
            "password=$DB_PASSWORD",
            "password=${DB_PASSWORD}",
            "PASSWORD: \"$CI_TOKEN\"",
            "password=",
            "password=\"\"",
            "tokens = \"many words\"",
            "page=1234567",
            "=:=:",
        ] {
            assert_eq!(redact(text), text);
        }
        // Hostile input stays linear.
        for unit in ["token: ", "token=$", "token=a(", "token='", "token=\"\\"] {
            let text = unit.repeat(400_000 / unit.len());
            let start = std::time::Instant::now();
            redact(&text);
            assert!(start.elapsed().as_secs() < 5, "{unit}");
        }
        let once = redact("token=abcdef");
        assert_eq!(redact(&once), once);
    }

    #[test]
    fn withheld_paths() {
        for p in [
            "CLAUDE.md",
            "web/Claude.md",
            "AGENTS.md",
            "a/AGENTS.override.md",
            ".mcp.json",
            ".claude/settings.json",
            "x/.codex/config.toml",
            ".agents/skills/a/SKILL.md",
            ".claude/CLAUDE.md",
            "certs/server.key",
        ] {
            assert!(withheld_path(p, false), "{p}");
            // Only written guidance is shown to a trusted checkout.
            let guidance = matches!(p, "CLAUDE.md" | "web/Claude.md" | "AGENTS.md");
            assert_eq!(withheld_path(p, true), !guidance, "{p}");
        }
        for p in [
            "docs/AI_AGENTS.md",
            "src/claude.rs",
            "mcp.json",
            "claude/x.md",
        ] {
            assert!(!withheld_path(p, false) && !withheld_path(p, true), "{p}");
        }
    }

    #[test]
    fn deploy_jobs() {
        let none: Vec<String> = Vec::new();
        assert!(deploys("deploy", Some("production"), &none));
        assert!(!deploys("deploy", None, &none));
        let names = vec!["ship".to_owned()];
        for yes in ["ship", "ship 1/2", "ship: [eu]"] {
            assert!(deploys(yes, None, &names), "{yes}");
        }
        assert!(!deploys("shipping", None, &names));
        assert!(!deploys("deploy", Some("production"), &names));

        let one = [("deploy", Some("dev")), ("rollback-api", Some("dev"))];
        assert_eq!(jobs_to_start(&one, false), [true, false]);
        let two = [("a", Some("staging")), ("b", Some("Production"))];
        assert_eq!(jobs_to_start(&two, false), [false, true]);
        assert_eq!(jobs_to_start(&two, true), [true, true]);
        let unclear = [("a", Some("eu")), ("b", Some("us"))];
        assert_eq!(jobs_to_start(&unclear, false), [false, false]);
    }

    #[test]
    fn attachment_names_are_plain() {
        assert_eq!(attachment_name(7, "Bild 1/../ü.png"), "7-Bild_1_..__.png");
        for n in [
            "../../etc/passwd",
            "a\nb",
            "..",
            "",
            "x".repeat(300).as_str(),
        ] {
            let name = attachment_name(3, n);
            assert!(valid_attachment_name(&name), "{name}");
        }
        assert!(attachment_name(1, &format!("{}.png", "x".repeat(300))).ends_with(".png"));
        for bad in ["", "..", "a.png", "1/x", "1-a b"] {
            assert!(!valid_attachment_name(bad), "{bad}");
        }
    }

    #[test]
    fn run_reports_are_bounded() {
        let limits = |status: &str| PlanLimits {
            status: status.into(),
            five_hour_used: Some(0.42),
            five_hour_resets_at: Some(5),
            seven_day_used: Some(f64::NAN),
            seven_day_resets_at: Some(1_800_000_000),
        };
        let r = RunReport {
            model: Some("claude <x>".into()),
            context_tokens: Some(-1),
            context_window: Some(200_000),
            limits: Some(limits("allowed")),
        }
        .sanitized();
        assert_eq!((r.model, r.context_tokens), (None, None));
        assert_eq!(r.context_window, Some(200_000));
        let l = r.limits.unwrap();
        assert_eq!(
            (l.five_hour_used, l.five_hour_resets_at),
            (Some(0.42), None)
        );
        assert_eq!(
            (l.seven_day_used, l.seven_day_resets_at),
            (None, Some(1_800_000_000))
        );
        let odd = RunReport {
            limits: Some(limits("<b>")),
            ..Default::default()
        };
        assert_eq!(odd.sanitized().limits, None);
    }

    #[test]
    fn branches_and_slugs() {
        assert!(valid_branch("ai/issue-12-fix-login"));
        assert!(valid_branch("ai/fix-77"));
        for b in [
            "main",
            "ai/",
            "ai/../main",
            "ai/x.lock",
            "ai/X",
            "ai/a b",
            "ai//x",
            "refs/heads/ai/x",
        ] {
            assert!(!valid_branch(b), "{b}");
        }
        assert_eq!(slug("Fix the Login: page!", 40), "fix-the-login-page");
        assert_eq!(slug("ÜÄ", 40), "");
        assert_eq!(slug("a".repeat(100).as_str(), 10).len(), 10);
    }

    #[test]
    fn usage_is_sanitized() {
        let u = Usage {
            cost_usd: Some(f64::NAN),
            tokens_in: Some(-1),
            tokens_out: Some(10),
            duration_ms: Some(5),
        }
        .sanitized();
        assert_eq!(u.cost_usd, None);
        assert_eq!(u.tokens_in, None);
        assert_eq!(u.tokens_out, Some(10));
    }

    #[test]
    fn schemas_are_closed_objects() {
        for k in Kind::ALL {
            let s = json_schema(k);
            assert_eq!(s["additionalProperties"], json!(false), "{k}");
        }
    }
}

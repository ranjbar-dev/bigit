//! What the agent sees, built when its job is dispatched and computed with the
//! requester's current permissions (a requester who lost Developer access fails the task).
//! Repository paths that look like secrets (`.env`, keys, credential stores) are left out
//! of diffs; every piece of text users, programs or the repository wrote is fenced (see
//! `prompt`).
use super::prompt::{Fence, prompt, version};
use super::*;
use crate::refs::storage;
use bigit_core::ai as rules;
use bigit_git::diff::{DiffLimits, LineKind};
use serde_json::{Value, json};

/// Caps of the fenced sections, in bytes.
const TITLE: usize = 1024;
const DESCRIPTION: usize = 32 * 1024;
const COMMENT: usize = 4 * 1024;
const COMMENTS: i64 = 20;
const DIFF: usize = 200 * 1024;
const LOG: i64 = 64 * 1024;
/// Commits listed (one page of the Git layer, `bigit_git::compare::MAX_PAGE`).
const COMMITS: usize = bigit_git::compare::MAX_PAGE;
/// Added lines listed per file in `task.json` (review comment targets).
const ADDED_LINES: usize = 500;

pub(crate) struct Built {
    pub context: Value,
    pub prompt: String,
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

/// The changed files of `base..head` for the prompt and for `task.json`.
struct DiffText {
    files: Vec<Value>,
    text: String,
    omitted: Vec<String>,
}

async fn diff(project: i64, base: String, head: String) -> Result<DiffText> {
    storage::run(move || {
        let root = storage::root(project)?;
        let limits = DiffLimits {
            max_files: 300,
            max_lines: 20_000,
            max_bytes: 2 * 1024 * 1024,
            ..DiffLimits::default()
        };
        let d = bigit_git::diff::diff(&root, &base, &head, &limits).map_err(|_| ERROR)?;
        let mut files = Vec::new();
        let mut text = String::new();
        let mut omitted = Vec::new();
        for f in d.files {
            let path = f.stat.new_path.clone();
            if rules::sensitive_path(&path) || rules::sensitive_path(&f.stat.old_path) {
                omitted.push(path);
                continue;
            }
            let mut added = Vec::new();
            text.push_str(&format!(
                "--- a/{}\n+++ b/{}\n",
                f.stat.old_path, f.stat.new_path
            ));
            if f.stat.binary || f.too_large || f.collapsed || f.submodule {
                text.push_str("(contents not shown)\n");
            }
            for h in &f.hunks {
                text.push_str(&h.header);
                text.push('\n');
                for l in &h.lines {
                    let sign = match l.kind {
                        LineKind::Added => {
                            if added.len() < ADDED_LINES
                                && let Some(n) = l.new_line
                            {
                                added.push(n);
                            }
                            '+'
                        }
                        LineKind::Removed => '-',
                        LineKind::Context => ' ',
                    };
                    text.push(sign);
                    text.push_str(&l.text);
                    text.push('\n');
                }
            }
            files.push(json!({
                "path": path, "old_path": f.stat.old_path, "status": f.stat.status.as_str(),
                "added_lines": added, "contents_shown": !(f.stat.binary || f.too_large || f.collapsed || f.submodule),
            }));
        }
        Ok(DiffText {
            files,
            text,
            omitted,
        })
    })
    .await
}

async fn commits(project: i64, base: Option<String>, head: String) -> Result<Vec<String>> {
    storage::run(move || {
        let root = storage::root(project)?;
        let page = bigit_git::compare::commits(&root, base.as_deref(), &head, 0, COMMITS)
            .map_err(|_| ERROR)?;
        Ok(page
            .commits
            .into_iter()
            .map(|c| format!("{} {}", &c.id[..12.min(c.id.len())], c.message.trim_end()))
            .collect())
    })
    .await
}

async fn merge_base(project: i64, a: String, b: String) -> Result<Option<String>> {
    storage::run(move || {
        let root = storage::root(project)?;
        bigit_git::compare::merge_base(&root, &a, &b).map_err(|_| ERROR)
    })
    .await
}

fn comment_text(rows: &[db::Comment]) -> String {
    rows.iter()
        .map(|c| {
            let mut body = c.body.clone();
            if rules::truncate(&mut body, COMMENT) {
                body.push_str(" [...]");
            }
            format!("{} wrote at {}:\n{}\n\n", c.author, c.created_at, body)
        })
        .collect()
}

fn redacted(v: &str) -> String {
    rules::redact(v)
}

/// Builds the context and prompt of `task` as its requester.
pub(crate) async fn build(pool: &PgPool, task: &db::Task, kind: Kind) -> Result<Built> {
    let user = task.requested_by;
    let p = db::project(pool, user, task.project_id)
        .await
        .map_err(internal)?
        .ok_or(DENIED)?;
    if p.level < DEVELOPER {
        return Err(DENIED);
    }
    let mut fence = Fence::new();
    let mut ctx = json!({
        "kind": kind.as_str(),
        "project": {"path": p.full_path, "default_branch": p.default_branch},
        "prompt_version": version(kind),
    });
    let iid = task.input.get("iid").and_then(Value::as_i64);
    let iid_text = iid.map(|i| i.to_string()).unwrap_or_default();
    let mut target_text = String::new();
    let mut from_text = "";
    let mut message = String::new();
    if let Some(r) = task.prompt_text.as_deref() {
        ctx["request"] = json!(redacted(r));
    }
    match kind {
        Kind::MrReview | Kind::MrDescription | Kind::MentionAnswer
            if task.target_type == "merge_request" =>
        {
            let m = bigit_db::merge_requests::get(pool, p.id, iid.ok_or(ERROR)?)
                .await
                .map_err(internal)?
                .ok_or(DENIED)?;
            if !db::mr_visible(pool, user, m.id).await.map_err(internal)? {
                return Err(DENIED);
            }
            target_text = format!("merge request !{}", m.iid);
            fence.section("merge_request_title", &m.title, TITLE);
            fence.section("merge_request_description", &m.description, DESCRIPTION);
            ctx["merge_request"] = json!({
                "iid": m.iid, "title": redacted(&m.title), "description": redacted(&m.description),
                "source_branch": m.source_branch, "target_branch": m.target_branch,
            });
            let version = task.input.get("version");
            let (base, head) = match version {
                Some(v) => (
                    s(v, "base_sha").unwrap_or(&m.base_sha).to_owned(),
                    s(v, "head_sha").unwrap_or(&m.head_sha).to_owned(),
                ),
                None => (m.base_sha.clone(), m.head_sha.clone()),
            };
            if kind == Kind::MentionAnswer {
                let rows = db::comments(pool, "mr", m.id, COMMENTS)
                    .await
                    .map_err(internal)?;
                fence.section("discussion", &comment_text(&rows), DESCRIPTION);
                fence.section(
                    "question",
                    task.prompt_text.as_deref().unwrap_or(""),
                    COMMENT,
                );
                ctx["question"] = json!(redacted(task.prompt_text.as_deref().unwrap_or("")));
            } else {
                if kind == Kind::MrDescription {
                    let list = commits(p.id, Some(base.clone()), head.clone()).await?;
                    fence.section("commits", &list.join("\n"), DESCRIPTION);
                }
                let d = diff(p.id, base, head).await?;
                fence.section("diff", &d.text, DIFF);
                ctx["diff"] = json!(d.files);
                ctx["omitted_files"] = json!(d.omitted);
                ctx["version"] = version.cloned().unwrap_or(Value::Null);
            }
        }
        Kind::MrReview => return Err(ERROR),
        Kind::MrDescription => {
            let input = &task.input;
            let (source, target) = (
                s(input, "source_sha").ok_or(ERROR)?.to_owned(),
                s(input, "target_sha").ok_or(ERROR)?.to_owned(),
            );
            let base = merge_base(p.id, target.clone(), source.clone())
                .await?
                .ok_or(Status::UNPROCESSABLE_ENTITY)?;
            let list = commits(p.id, Some(base.clone()), source.clone()).await?;
            fence.section(
                "branches",
                &format!(
                    "source: {}\ntarget: {}",
                    s(input, "source_branch").unwrap_or(""),
                    s(input, "target_branch").unwrap_or("")
                ),
                TITLE,
            );
            fence.section("commits", &list.join("\n"), DESCRIPTION);
            let d = diff(p.id, base, source).await?;
            fence.section("diff", &d.text, DIFF);
            ctx["diff"] = json!(d.files);
            ctx["omitted_files"] = json!(d.omitted);
        }
        Kind::MentionAnswer | Kind::ImplementIssue | Kind::Triage => {
            let i = db::issue(pool, user, p.id, iid.ok_or(ERROR)?)
                .await
                .map_err(internal)?
                .ok_or(DENIED)?;
            if kind == Kind::ImplementIssue && i.confidential {
                return Err(DENIED);
            }
            target_text = format!("issue #{}", i.iid);
            fence.section("issue_title", &i.title, TITLE);
            fence.section("issue_description", &i.description, DESCRIPTION);
            ctx["issue"] = json!({"iid": i.iid, "title": redacted(&i.title),
                "description": redacted(&i.description)});
            if kind != Kind::Triage {
                let rows = db::comments(pool, "issue", i.id, COMMENTS)
                    .await
                    .map_err(internal)?;
                fence.section("comments", &comment_text(&rows), DESCRIPTION);
            }
            match kind {
                Kind::MentionAnswer => {
                    fence.section(
                        "question",
                        task.prompt_text.as_deref().unwrap_or(""),
                        COMMENT,
                    );
                    ctx["question"] = json!(redacted(task.prompt_text.as_deref().unwrap_or("")));
                }
                Kind::ImplementIssue => {}
                _ => {
                    let labels = db::label_titles(pool, p.id, 200).await.map_err(internal)?;
                    let open = db::open_issues(pool, p.id, i.id, 100)
                        .await
                        .map_err(internal)?;
                    fence.section("labels", &labels.join("\n"), DESCRIPTION);
                    let list: String = open
                        .iter()
                        .map(|o| format!("#{} {}\n", o.iid, o.title))
                        .collect();
                    fence.section("open_issues", &list, DESCRIPTION);
                    ctx["labels"] = json!(labels);
                    ctx["open_issues"] = json!(
                        open.iter()
                            .map(|o| json!({"iid": o.iid, "title": redacted(&o.title)}))
                            .collect::<Vec<_>>()
                    );
                }
            }
        }
        Kind::FixPipeline => {
            let job = db::ci_job(pool, p.id, task.target_id)
                .await
                .map_err(internal)?
                .ok_or(DENIED)?;
            let size = db::trace_size(pool, job.id).await.map_err(internal)?;
            let start = (size - LOG).max(0);
            let log = bigit_db::ci::files::trace(pool, job.id, start, LOG)
                .await
                .map_err(internal)?;
            let log = String::from_utf8_lossy(&log);
            fence.section(
                "job",
                &format!(
                    "name: {}\nstage: {}\nref: {}\nfailure_reason: {}",
                    job.name,
                    job.stage,
                    job.ref_name,
                    job.failure_reason.as_deref().unwrap_or("unknown")
                ),
                TITLE,
            );
            fence.section("job_log_tail", &log, LOG as usize);
            ctx["job"] = json!({"id": job.id, "name": redacted(&job.name), "stage": job.stage,
                "ref": job.ref_name, "failure_reason": job.failure_reason});
        }
        Kind::ReleaseNotes => {
            let input = &task.input;
            let (from, to) = (
                s(input, "from_sha").ok_or(ERROR)?.to_owned(),
                s(input, "to_sha").ok_or(ERROR)?.to_owned(),
            );
            let list = commits(p.id, Some(from), to).await?;
            fence.section(
                "range",
                &format!(
                    "from: {}\nto: {}",
                    s(input, "from_ref").unwrap_or(""),
                    s(input, "to_ref").unwrap_or("")
                ),
                TITLE,
            );
            fence.section("commits", &list.join("\n"), DIFF);
            ctx["range"] = json!({"from": s(input, "from_ref"), "to": s(input, "to_ref")});
        }
        Kind::CiConvert => {
            let input = &task.input;
            from_text = if s(input, "from") == Some("github") {
                "GitHub Actions"
            } else {
                "GitLab CI"
            };
            fence.section(
                "source_configuration",
                s(input, "content").unwrap_or(""),
                service::MAX_CONTENT,
            );
            ctx["from"] = json!(s(input, "from"));
        }
        Kind::CveFix => {
            let vuln = s(&task.input, "vulnerability_id").ok_or(ERROR)?;
            let f = db::finding(pool, p.id, task.target_id, vuln)
                .await
                .map_err(internal)?
                .ok_or(DENIED)?;
            let text = format!(
                "vulnerability: {}\nseverity: {}\npackage: {}\ninstalled: {}\nfixed in: {}\ntitle: {}\nimage: {}@{}\ntarget: {}",
                f.vulnerability_id,
                f.severity,
                f.package_name,
                f.installed_version.as_deref().unwrap_or("unknown"),
                f.fixed_version.as_deref().unwrap_or("unknown"),
                f.title.as_deref().unwrap_or(""),
                f.repository,
                f.manifest_digest,
                f.target.as_deref().unwrap_or("")
            );
            fence.section("finding", &text, DESCRIPTION);
            ctx["finding"] = json!({"vulnerability_id": f.vulnerability_id, "severity": f.severity,
                "package": f.package_name, "installed_version": f.installed_version,
                "fixed_version": f.fixed_version});
        }
        Kind::Chat => {
            let c = chat::context(pool, task, &p, &mut fence, &mut ctx).await?;
            target_text = c.branch;
            message = super::prompt::member_text(&c.message, fence.nonce());
        }
    }
    // The requester's own instructions (a mention answer has them as its question, a chat
    // as its message).
    if !matches!(kind, Kind::MentionAnswer | Kind::Chat)
        && let Some(r) = task.prompt_text.as_deref()
    {
        fence.section("request", r, COMMENT);
    }
    let project = p.full_path.clone();
    let vars = [
        ("project", project.as_str()),
        ("iid", iid_text.as_str()),
        ("target", target_text.as_str()),
        ("from", from_text),
        ("message", message.as_str()),
    ];
    let prompt = prompt(kind, &vars, fence);
    Ok(Built {
        context: ctx,
        prompt,
    })
}

//! Issue, merge request and pipeline notification emails (plain text and HTML).
//!
//! Headers follow GitLab's `Notify` mailer so mail clients thread and filter the same way:
//! the first email about an object carries its root `Message-ID`, later ones reply to it
//! with `In-Reply-To`/`References`, and `List-Id`, `X-BiGit-*`, `Auto-Submitted` and the
//! RFC 8058 one-click `List-Unsubscribe` headers are set. All user text is reduced to plain
//! text without control characters before it reaches a header or the body, and lettre
//! encodes every header value, so titles, names and notes cannot add headers.
use crate::{
    MailError, Mailer, origin,
    template::{Page, Row, Tone},
};
use bigit_core::notifications::{Action, Reason, excerpt, line};
use lettre::{
    Message,
    message::header::{Header, HeaderName, HeaderValue},
};
use secrecy::{ExposeSecret, SecretString};

/// Longest quoted note or description, in characters.
const EXCERPT_CHARS: usize = 4000;

macro_rules! text_header {
    ($($ty:ident => $name:literal),* $(,)?) => {$(
        #[derive(Clone)]
        pub(crate) struct $ty(pub(crate) String);
        impl Header for $ty {
            fn name() -> HeaderName {
                HeaderName::new_from_ascii_str($name)
            }
            fn parse(s: &str) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
                Ok(Self(s.to_owned()))
            }
            fn display(&self) -> HeaderValue {
                HeaderValue::new(Self::name(), self.0.clone())
            }
        }
    )*};
}

text_header! {
    ListId => "List-Id",
    ListUnsubscribe => "List-Unsubscribe",
    ListUnsubscribePost => "List-Unsubscribe-Post",
    AutoSubmitted => "Auto-Submitted",
    Precedence => "Precedence",
    AutoResponseSuppress => "X-Auto-Response-Suppress",
    Project => "X-BiGit-Project",
    ProjectId => "X-BiGit-Project-Id",
    ProjectPath => "X-BiGit-Project-Path",
    IssueId => "X-BiGit-Issue-ID",
    IssueIid => "X-BiGit-Issue-IID",
    MergeRequestId => "X-BiGit-MergeRequest-ID",
    MergeRequestIid => "X-BiGit-MergeRequest-IID",
    NotificationReason => "X-BiGit-NotificationReason",
    PipelineId => "X-BiGit-Pipeline-Id",
    PipelineRef => "X-BiGit-Pipeline-Ref",
    PipelineStatus => "X-BiGit-Pipeline-Status",
}

/// A failed or fixed pipeline email (GitLab's `pipeline_failed_email` /
/// `pipeline_fixed_email`), resolved for the user who started the pipeline.
pub struct PipelineEmail<'a> {
    /// `failed` or `fixed`.
    pub status: &'a str,
    pub pipeline_id: i64,
    pub pipeline_iid: i64,
    pub project_id: i64,
    pub project_name: &'a str,
    /// Validated namespace path segments (`[a-z0-9_-]`, `/`-separated).
    pub project_path: &'a str,
    pub ref_name: &'a str,
    pub tag: bool,
    pub mr_iid: Option<i64>,
    /// Full 40-hex commit SHA.
    pub sha: &'a str,
    pub commit_title: &'a str,
    /// `(name, username)` of the user who started it.
    pub triggered_by: Option<(&'a str, &'a str)>,
    /// `(job id, stage, name)` of the failed jobs shown (already capped).
    pub failed_jobs: &'a [(i64, &'a str, &'a str)],
    /// How many failed jobs there are in all.
    pub failed_total: usize,
}

/// One notification email, fully resolved for its recipient.
pub struct Notification<'a> {
    /// The per-recipient job; makes retried emails keep one `Message-ID`.
    pub job_id: i64,
    pub action: Action,
    pub reason: Reason,
    /// `issue` or `mr`.
    pub target_type: &'a str,
    pub target_id: i64,
    pub iid: i64,
    pub title: &'a str,
    pub project_id: i64,
    pub project_name: &'a str,
    /// Validated namespace path segments (`[a-z0-9_-]`, `/`-separated).
    pub project_path: &'a str,
    pub actor_name: &'a str,
    pub actor_username: &'a str,
    pub note_id: Option<i64>,
    /// The note or description to quote, if the action quotes text.
    pub text: Option<&'a str>,
    /// `(source, target)` branches of a new merge request.
    pub branches: Option<(&'a str, &'a str)>,
    pub unsubscribe: &'a SecretString,
}

/// The host part of the external URL, for `Message-ID` and `List-Id` domains.
pub fn host() -> String {
    let origin = origin();
    let rest = origin.split_once("://").map_or(origin.as_str(), |(_, r)| r);
    let host = rest.split(['/', ':']).next().unwrap_or_default();
    if !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        host.to_ascii_lowercase()
    } else {
        "bigit.invalid".into()
    }
}

fn path_ok(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 703
        && path.split('/').all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        })
}

fn verb(action: Action) -> &'static str {
    match action {
        Action::NewIssue | Action::NewMergeRequest => "opened",
        Action::NewNote => "commented on",
        Action::Reassign => "changed the assignees of",
        Action::ReviewRequested => "requested a review on",
        Action::Close => "closed",
        Action::Reopen => "reopened",
        Action::Merge => "merged",
        Action::Approve => "approved",
        Action::Unapprove => "revoked approval for",
        Action::Push => "pushed new commits to",
        Action::NewMentions => "mentioned you in",
    }
}

impl Mailer {
    /// Render a notification for `to`. Fails only on an invalid address or project path.
    pub fn notification(&self, to: &str, n: &Notification<'_>) -> Result<Message, MailError> {
        let (kind, noun, sigil, segment, root) = match n.target_type {
            "issue" => ("issue", "issue", '#', "issues", "issue"),
            "mr" => (
                "merge request",
                "merge request",
                '!',
                "merge_requests",
                "merge_request",
            ),
            _ => return Err(MailError::Configuration),
        };
        if !path_ok(n.project_path) || !crate::valid_email(to) {
            return Err(MailError::Configuration);
        }
        let host = host();
        let base = origin();
        let title = line(n.title, 255);
        let project = line(n.project_name, 128);
        let actor = line(n.actor_name, 128);
        let username = line(n.actor_username, 63);
        let thread = format!("<{root}_{}@{host}>", n.target_id);
        let subject = format!("{project} | {title} ({sigil}{})", n.iid);
        let mut url = format!("{base}/{}/-/{segment}/{}", n.project_path, n.iid);
        if let Some(note) = n.note_id {
            url.push_str(&format!("#note_{note}"));
        }

        let mut body = format!(
            "{actor} (@{username}) {} {noun} {sigil}{} in {}:\n\n{title}\n",
            verb(n.action),
            n.iid,
            n.project_path
        );
        if let Some((source, target)) = n.branches {
            body.push_str(&format!(
                "\nSource branch: {}\nTarget branch: {}\n",
                line(source, 255),
                line(target, 255)
            ));
        }
        if let Some(text) = n.text.map(|t| excerpt(t, EXCERPT_CHARS))
            && !text.is_empty()
        {
            body.push('\n');
            body.push_str(&text);
            body.push('\n');
        }
        let mut rows = vec![Row::link(
            "Project",
            project.clone(),
            format!("{base}/{}", n.project_path),
        )];
        if let Some((source, target)) = n.branches {
            rows.push(Row::new("Source branch", line(source, 255)));
            rows.push(Row::new("Target branch", line(target, 255)));
        }
        let why = match n.reason {
            Reason::Assigned => "you are assigned".to_owned(),
            Reason::ReviewRequested => "your review was requested".to_owned(),
            Reason::Mentioned => "you were mentioned".to_owned(),
            Reason::Subscribed => format!("you are subscribed to this {kind}"),
            Reason::Default => format!("of your notification settings for {}", n.project_path),
        };
        body.push_str(&format!(
            "\n-- \nView it on BiGit: {url}\nYou are receiving this email because {why}.\n\
             Notification settings: {base}/-/profile/notifications\n"
        ));

        let page = Page {
            tone: if n.action == Action::Merge || n.action == Action::Approve {
                Tone::Good
            } else {
                Tone::Neutral
            },
            heading: format!("{title} ({sigil}{})", n.iid),
            intro: vec![format!(
                "{actor} (@{username}) {} this {noun}.",
                verb(n.action)
            )],
            rows,
            quote: n
                .text
                .map(|t| excerpt(t, EXCERPT_CHARS))
                .filter(|t| !t.is_empty()),
            button: Some((format!("View {noun}"), url.clone())),
            footer: format!("You are receiving this email because {why}."),
            settings: true,
            ..Page::default()
        };
        let mut builder = Message::builder()
            .from(self.from.clone())
            .to(to.parse().map_err(|_| MailError::Configuration)?)
            .subject(if n.action.starts_thread() {
                subject
            } else {
                format!("Re: {subject}")
            });
        builder = if n.action.starts_thread() {
            builder.message_id(Some(thread))
        } else {
            builder
                .message_id(Some(format!("<notification_{}@{host}>", n.job_id)))
                .in_reply_to(thread.clone())
                .references(thread)
        };
        builder = builder
            .header(ListId(format!(
                "<{}.{}.{host}>",
                n.project_path.replace('/', "."),
                n.project_id
            )))
            .header(ListUnsubscribe(format!(
                "<{base}/api/v1/notifications/unsubscribe/{}>",
                n.unsubscribe.expose_secret()
            )))
            .header(ListUnsubscribePost("List-Unsubscribe=One-Click".into()))
            .header(AutoSubmitted("auto-generated".into()))
            .header(Precedence("bulk".into()))
            .header(AutoResponseSuppress("All".into()))
            .header(Project(project))
            .header(ProjectId(n.project_id.to_string()))
            .header(ProjectPath(n.project_path.to_owned()));
        builder = if n.target_type == "issue" {
            builder
                .header(IssueId(n.target_id.to_string()))
                .header(IssueIid(n.iid.to_string()))
        } else {
            builder
                .header(MergeRequestId(n.target_id.to_string()))
                .header(MergeRequestIid(n.iid.to_string()))
        };
        if n.reason != Reason::Default {
            builder = builder.header(NotificationReason(n.reason.as_str().into()));
        }
        builder
            .multipart(page.body(body)?)
            .map_err(|_| MailError::Configuration)
    }
}

impl Mailer {
    /// Render a pipeline email for `to`. Only names, the commit title and links: no job
    /// log, variable or other content of the pipeline.
    pub fn pipeline(&self, to: &str, p: &PipelineEmail<'_>) -> Result<Message, MailError> {
        let (headline, word) = match p.status {
            "failed" => ("Your pipeline has failed.", "Failed"),
            "fixed" => ("Your pipeline has been fixed!", "Fixed"),
            _ => return Err(MailError::Configuration),
        };
        if !path_ok(p.project_path)
            || !crate::valid_email(to)
            || p.sha.len() != 40
            || !p.sha.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(MailError::Configuration);
        }
        let host = host();
        let base = origin();
        let project = line(p.project_name, 128);
        let ref_name = line(p.ref_name, 255);
        let short = &p.sha[..8];
        let path = p.project_path;
        let subject = format!("{project} | {word} pipeline for {ref_name} | {short}");
        let mut body = format!("{headline}\n\nProject: {project} ({base}/{path})\n");
        match p.mr_iid {
            Some(iid) => body.push_str(&format!(
                "Merge request: !{iid} ({base}/{path}/-/merge_requests/{iid})\n"
            )),
            None if p.tag => body.push_str(&format!("Tag: {ref_name}\n")),
            None => body.push_str(&format!("Branch: {ref_name}\n")),
        }
        body.push_str(&format!(
            "Commit: {short} ({base}/{path}/-/commit/{})\nCommit title: {}\n",
            p.sha,
            line(p.commit_title, 255)
        ));
        if let Some((name, username)) = p.triggered_by {
            body.push_str(&format!(
                "Triggered by: {} (@{})\n",
                line(name, 128),
                line(username, 63)
            ));
        }
        body.push_str(&format!(
            "\nPipeline #{} ({base}/{path}/-/pipelines/{})\n",
            p.pipeline_id, p.pipeline_id
        ));
        if p.status == "failed" && p.failed_total > 0 {
            body.push_str(&format!(
                "\n{} failed job{}:\n",
                p.failed_total,
                if p.failed_total == 1 { "" } else { "s" }
            ));
            for (id, stage, name) in p.failed_jobs {
                body.push_str(&format!(
                    "  {} / {} ({base}/{path}/-/jobs/{id})\n",
                    line(stage, 255),
                    line(name, 255)
                ));
            }
            if p.failed_total > p.failed_jobs.len() {
                body.push_str(&format!(
                    "  and {} more\n",
                    p.failed_total - p.failed_jobs.len()
                ));
            }
        }
        body.push_str(&format!(
            "\n-- \nBiGit\nYou are receiving this email because you started this pipeline.\n\
             Notification settings: {base}/-/profile/notifications\n"
        ));
        let mut rows = vec![Row::link(
            "Project",
            project.clone(),
            format!("{base}/{path}"),
        )];
        match p.mr_iid {
            Some(iid) => rows.push(Row::link(
                "Merge request",
                format!("!{iid}"),
                format!("{base}/{path}/-/merge_requests/{iid}"),
            )),
            None if p.tag => rows.push(Row::new("Tag", ref_name.clone())),
            None => rows.push(Row::new("Branch", ref_name.clone())),
        }
        rows.push(Row::link(
            "Commit",
            format!("{short} {}", line(p.commit_title, 255)),
            format!("{base}/{path}/-/commit/{}", p.sha),
        ));
        if let Some((name, username)) = p.triggered_by {
            rows.push(Row::new(
                "Triggered by",
                format!("{} (@{})", line(name, 128), line(username, 63)),
            ));
        }
        let failed = p.status == "failed";
        if failed {
            for (n, (id, stage, name)) in p.failed_jobs.iter().enumerate() {
                rows.push(Row::link(
                    if n == 0 { "Failed jobs" } else { "" },
                    format!("{} / {}", line(stage, 255), line(name, 255)),
                    format!("{base}/{path}/-/jobs/{id}"),
                ));
            }
            if p.failed_total > p.failed_jobs.len() {
                rows.push(Row::new(
                    "",
                    format!("and {} more", p.failed_total - p.failed_jobs.len()),
                ));
            }
        }
        let page = Page {
            tone: if failed { Tone::Bad } else { Tone::Good },
            heading: headline.into(),
            intro: vec![format!(
                "Pipeline #{} for {ref_name} in {project} {}.",
                p.pipeline_iid,
                if failed { "failed" } else { "passes again" }
            )],
            rows,
            button: Some((
                "View pipeline".into(),
                format!("{base}/{path}/-/pipelines/{}", p.pipeline_id),
            )),
            footer: "You are receiving this email because you started this pipeline.".into(),
            settings: true,
            ..Page::default()
        };
        Message::builder()
            .from(self.from.clone())
            .to(to.parse().map_err(|_| MailError::Configuration)?)
            .subject(subject)
            .message_id(Some(format!(
                "<pipeline_{}_{}@{host}>",
                p.pipeline_id, p.status
            )))
            .header(ListId(format!(
                "<{}.{}.{host}>",
                path.replace('/', "."),
                p.project_id
            )))
            .header(AutoSubmitted("auto-generated".into()))
            .header(Precedence("bulk".into()))
            .header(AutoResponseSuppress("All".into()))
            .header(Project(project))
            .header(ProjectId(p.project_id.to_string()))
            .header(ProjectPath(path.to_owned()))
            .header(PipelineId(p.pipeline_id.to_string()))
            .header(PipelineRef(ref_name))
            .header(PipelineStatus(p.status.to_owned()))
            .multipart(page.body(body)?)
            .map_err(|_| MailError::Configuration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mailer() -> Mailer {
        Mailer {
            transport: crate::Transport::Smtp(
                lettre::AsyncSmtpTransport::<lettre::Tokio1Executor>::unencrypted_localhost(),
            ),
            from: "BiGit <bigit@example.test>".parse().unwrap(),
        }
    }

    fn render(n: &Notification<'_>) -> String {
        String::from_utf8(
            mailer()
                .notification("dev@example.test", n)
                .unwrap()
                .formatted(),
        )
        .unwrap()
    }

    fn headers(raw: &str) -> Vec<&str> {
        raw.split("\r\n\r\n")
            .next()
            .unwrap()
            .split("\r\n")
            .collect()
    }

    #[test]
    fn hostile_text_cannot_add_headers() {
        // As long as the longest real token, which must not be folded or encoded.
        let long = format!("tok_en-1{}", "A".repeat(116));
        let token = SecretString::from(long.clone());
        let n = Notification {
            job_id: 5,
            action: Action::NewNote,
            reason: Reason::Mentioned,
            target_type: "issue",
            target_id: 77,
            iid: 3,
            title: "Crash\r\nBcc: victim@example.test\r\n\r\nInjected body",
            project_id: 9,
            project_name: "App\nX-Evil: 1",
            project_path: "team/app",
            actor_name: "Eve\r\nCc: other@example.test",
            actor_username: "eve",
            note_id: Some(12),
            text: Some("hello\r\nTo: x@example.test\u{0}\u{1b}[31m"),
            branches: None,
            unsubscribe: &token,
        };
        let message = mailer().notification("dev@example.test", &n).unwrap();
        let to: Vec<String> = message
            .envelope()
            .to()
            .iter()
            .map(|a| a.to_string())
            .collect();
        assert_eq!(to, ["dev@example.test"]);
        let raw = String::from_utf8(message.formatted()).unwrap();
        for h in headers(&raw) {
            for forbidden in ["Bcc:", "Cc:", "X-Evil:", "To: x@"] {
                assert!(!h.starts_with(forbidden), "{h}");
            }
        }
        assert!(!raw.contains('\u{0}') && !raw.contains('\u{1b}'));
        assert!(raw.contains("Subject: Re: App X-Evil: 1 | Crash  Bcc: victim@example.test"));
        assert!(raw.contains("In-Reply-To: <issue_77@"));
        assert!(raw.contains("References: <issue_77@"));
        assert!(raw.contains("Message-ID: <notification_5@"));
        assert!(raw.contains("X-BiGit-NotificationReason: mentioned"));
        assert!(raw.contains("X-BiGit-Issue-IID: 3"));
        assert!(raw.contains("List-Id: <team.app.9."));
        assert!(raw.contains(&format!("/api/v1/notifications/unsubscribe/{long}>")));
        assert!(raw.contains("List-Unsubscribe-Post: List-Unsubscribe=One-Click"));
        assert!(raw.contains("Auto-Submitted: auto-generated"));
        assert!(raw.contains("/team/app/-/issues/3#note_12"));
    }

    #[test]
    fn new_objects_start_the_thread() {
        let token = SecretString::from("t");
        let n = Notification {
            job_id: 6,
            action: Action::NewMergeRequest,
            reason: Reason::ReviewRequested,
            target_type: "mr",
            target_id: 8,
            iid: 2,
            title: "Add feature",
            project_id: 9,
            project_name: "App",
            project_path: "team/app",
            actor_name: "Ada",
            actor_username: "ada",
            note_id: None,
            text: Some("Description"),
            branches: Some(("feature", "main")),
            unsubscribe: &token,
        };
        let raw = render(&n);
        assert!(raw.contains("Message-ID: <merge_request_8@"));
        assert!(!raw.contains("In-Reply-To"));
        assert!(raw.contains("Subject: App | Add feature (!2)"));
        assert!(raw.contains("X-BiGit-MergeRequest-ID: 8"));
        assert!(raw.contains("Source branch: feature"));
        let bad = Notification {
            project_path: "../etc",
            ..n
        };
        assert!(mailer().notification("dev@example.test", &bad).is_err());
        assert!(
            mailer()
                .notification("dev@example.test\r\nBcc: x@y", &n)
                .is_err()
        );
    }

    fn pipeline_email<'a>(jobs: &'a [(i64, &'a str, &'a str)]) -> PipelineEmail<'a> {
        PipelineEmail {
            status: "failed",
            pipeline_id: 41,
            pipeline_iid: 3,
            project_id: 9,
            project_name: "App\r\nBcc: victim@example.test",
            project_path: "team/app",
            ref_name: "main",
            tag: false,
            mr_iid: None,
            sha: "0123456789abcdef0123456789abcdef01234567",
            commit_title: "Fix\r\nX-Evil: 1",
            triggered_by: Some(("Ada", "ada")),
            failed_jobs: jobs,
            failed_total: 3,
        }
    }

    #[test]
    fn pipeline_emails_list_failed_jobs_and_links() {
        let jobs = [(7, "test", "rspec 1/2"), (8, "lint", "eslint")];
        let message = mailer()
            .pipeline("dev@example.test", &pipeline_email(&jobs))
            .unwrap();
        // Quoted-printable soft line breaks.
        let raw = String::from_utf8(message.formatted())
            .unwrap()
            .replace("=\r\n", "");
        for h in headers(&raw) {
            assert!(!h.starts_with("Bcc:") && !h.starts_with("X-Evil:"), "{h}");
        }
        assert!(raw.contains(
            "Subject: App  Bcc: victim@example.test | Failed pipeline for main | 01234567"
        ));
        assert!(raw.contains("X-BiGit-Pipeline-Id: 41"));
        assert!(raw.contains("X-BiGit-Pipeline-Status: failed"));
        assert!(raw.contains("Message-ID: <pipeline_41_failed@"));
        assert!(raw.contains("Your pipeline has failed."));
        assert!(raw.contains("BiGit\r\nYou are receiving this email"));
        assert!(raw.contains("Branch: main"));
        assert!(raw.contains("/team/app/-/pipelines/41"));
        assert!(raw.contains("test / rspec 1/2 ("));
        assert!(raw.contains("/team/app/-/jobs/8"));
        assert!(raw.contains("and 1 more"));
        assert!(raw.contains("Triggered by: Ada (@ada)"));
        assert!(raw.contains("/team/app/-/commit/0123456789abcdef0123456789abcdef01234567"));
        let fixed = PipelineEmail {
            status: "fixed",
            mr_iid: Some(5),
            failed_jobs: &[],
            failed_total: 0,
            ..pipeline_email(&jobs)
        };
        let raw = String::from_utf8(
            mailer()
                .pipeline("dev@example.test", &fixed)
                .unwrap()
                .formatted(),
        )
        .unwrap();
        assert!(raw.contains("Fixed pipeline for main"));
        assert!(raw.contains("Merge request: !5"));
        assert!(!raw.contains("failed job"));
        for bad in [
            PipelineEmail {
                status: "running",
                ..pipeline_email(&jobs)
            },
            PipelineEmail {
                project_path: "../x",
                ..pipeline_email(&jobs)
            },
            PipelineEmail {
                sha: "abc",
                ..pipeline_email(&jobs)
            },
        ] {
            assert!(mailer().pipeline("dev@example.test", &bad).is_err());
        }
    }
}

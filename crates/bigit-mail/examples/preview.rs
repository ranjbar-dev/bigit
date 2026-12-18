//! Writes one sample of each kind of email as an `.eml` file, to look at in a mail program:
//! `cargo run -p bigit-mail --features capture --example preview -- <directory>`
use bigit_core::notifications::{Action, Reason};
use bigit_mail::{
    Mailer,
    notification::{Notification, PipelineEmail},
};
use secrecy::SecretString;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::path::PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: preview <directory>")?,
    );
    let mailer = Mailer::capture();
    let token = SecretString::from("sample-link-code-that-does-not-work-anywhere");
    let to = "ann@example.test";
    let mut names = Vec::new();
    for event in ["reset", "invitation", "confirm_email"] {
        mailer
            .send(to, Some("Ann Lee"), event, Some(&token))
            .await?;
        names.push(event);
    }
    for event in ["login", "new_token", "password_changed"] {
        mailer.send(to, Some("Ann Lee"), event, None).await?;
        names.push(event);
    }
    let notification = Notification {
        job_id: 1,
        action: Action::NewNote,
        reason: Reason::Mentioned,
        target_type: "mr",
        target_id: 1,
        iid: 12,
        title: "Add keyset pagination to the audit log",
        project_id: 1,
        project_name: "Server",
        project_path: "team/server",
        actor_name: "Sam Reed",
        actor_username: "sam",
        note_id: Some(3),
        text: Some("@ann could you look at the index?\nIt reads far fewer rows now."),
        branches: None,
        unsubscribe: &token,
    };
    mailer
        .deliver(mailer.notification(to, &notification)?)
        .await?;
    names.push("comment");
    let pipeline = PipelineEmail {
        status: "failed",
        pipeline_id: 81,
        pipeline_iid: 14,
        project_id: 1,
        project_name: "Server",
        project_path: "team/server",
        ref_name: "main",
        tag: false,
        mr_iid: None,
        sha: "0123456789abcdef0123456789abcdef01234567",
        commit_title: "Fix the build",
        triggered_by: Some(("Ann Lee", "ann")),
        failed_jobs: &[(5, "test", "unit"), (6, "test", "lint")],
        failed_total: 2,
    };
    mailer.deliver(mailer.pipeline(to, &pipeline)?).await?;
    names.push("pipeline_failed");
    for (name, (_, raw)) in names.iter().zip(mailer.captured().await) {
        std::fs::write(dir.join(format!("{name}.eml")), raw)?;
    }
    Ok(())
}

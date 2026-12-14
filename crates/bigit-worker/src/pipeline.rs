//! Failed and fixed pipeline emails. The recipient (who started the pipeline), the
//! account, access to the project's pipelines and the notification level are checked
//! when the email is sent; `mention` and `disabled` get none (GitLab's custom
//! `failed_pipeline` / `fixed_pipeline` events are part of `participating` and `watch`).
use super::Worker;
use bigit_core::notifications::Level;
use bigit_db::{Job, ci::mail};
use bigit_mail::notification::PipelineEmail;

/// Failed jobs listed in one email.
const LISTED_JOBS: i64 = 30;

/// Whether a user at `level` gets pipeline emails.
pub(crate) fn wanted(level: &str) -> bool {
    matches!(
        Level::parse(level),
        Some(Level::Participating | Level::Watch)
    )
}

impl Worker {
    pub(crate) async fn pipeline(&self, job: &Job) -> anyhow::Result<()> {
        let data = &job.payload;
        let pipeline = data["pipeline_id"]
            .as_i64()
            .ok_or_else(|| anyhow::anyhow!("invalid pipeline"))?;
        let user = data["user_id"]
            .as_i64()
            .ok_or_else(|| anyhow::anyhow!("invalid user id"))?;
        let status = match data["status"].as_str() {
            Some(s @ ("failed" | "fixed")) => s,
            _ => anyhow::bail!("invalid pipeline email"),
        };
        let Some(m) = mail::pipeline_mail(&self.pool, pipeline, user).await? else {
            return Ok(());
        };
        // A retried pipeline may have moved on since the email was queued.
        let current = if status == "fixed" {
            "success"
        } else {
            "failed"
        };
        if m.status != current || !wanted(&m.level) {
            return Ok(());
        }
        let jobs = if status == "failed" {
            mail::failed_jobs(&self.pool, pipeline, 1000).await?
        } else {
            Vec::new()
        };
        let listed: Vec<(i64, &str, &str)> = jobs
            .iter()
            .take(LISTED_JOBS as usize)
            .map(|j| (j.id, j.stage.as_str(), j.name.as_str()))
            .collect();
        let message = self.mailer.pipeline(
            &m.email,
            &PipelineEmail {
                status,
                pipeline_id: pipeline,
                pipeline_iid: m.pipeline_iid,
                project_id: m.project_id,
                project_name: &m.project_name,
                project_path: &m.project_path,
                ref_name: &m.ref_name,
                tag: m.tag,
                mr_iid: m.mr_iid,
                sha: &m.sha,
                commit_title: &m.commit_title,
                triggered_by: m
                    .username
                    .as_deref()
                    .map(|u| (m.user_name.as_deref().unwrap_or(u), u)),
                failed_jobs: &listed,
                failed_total: jobs.len(),
            },
        )?;
        self.mailer.deliver(message).await?;
        Ok(())
    }
}

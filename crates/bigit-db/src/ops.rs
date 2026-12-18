//! Operations support: the rows `bigit-admin rotate-key` re-seals or re-derives
//! (docs/admin/KEY_ROTATION.md), and the gauges of the server's metrics listener.
//!
//! Rotation updates are compare-and-swap (`WHERE column = old value`), so a concurrent
//! write by the application (sealed with the new key) is never overwritten, and a rerun
//! after a crash only touches rows that still hold an old value.
use sqlx::{PgPool, Result};

/// Every column sealed with `MasterKey::seal_column` (associated data
/// `table:column:id`). The rotation test compares this list with the schema: every
/// `bytea` column whose name ends in `_enc` must appear here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SealedColumn {
    UserTotp,
    CiVariable,
    CiScheduleVariable,
    CiPipelineVariables,
    CiPipelineRequestVariables,
    WebhookSecret,
    MirrorCredentials,
    ImportCredentials,
    TelegramBot,
}

impl SealedColumn {
    pub const ALL: [SealedColumn; 9] = [
        Self::UserTotp,
        Self::CiVariable,
        Self::CiScheduleVariable,
        Self::CiPipelineVariables,
        Self::CiPipelineRequestVariables,
        Self::WebhookSecret,
        Self::MirrorCredentials,
        Self::ImportCredentials,
        Self::TelegramBot,
    ];

    pub fn table(self) -> &'static str {
        match self {
            Self::UserTotp => "users",
            Self::CiVariable => "ci_variables",
            Self::CiScheduleVariable => "ci_schedule_variables",
            Self::CiPipelineVariables => "ci_pipelines",
            Self::CiPipelineRequestVariables => "ci_pipeline_requests",
            Self::WebhookSecret => "webhooks",
            Self::MirrorCredentials => "mirrors",
            Self::ImportCredentials => "imports",
            Self::TelegramBot => "telegram_bot",
        }
    }

    pub fn column(self) -> &'static str {
        match self {
            Self::UserTotp => "totp_secret_enc",
            Self::CiVariable | Self::CiScheduleVariable => "value_enc",
            Self::CiPipelineVariables | Self::CiPipelineRequestVariables => "variables_enc",
            Self::WebhookSecret => "secret_enc",
            Self::MirrorCredentials | Self::ImportCredentials => "credentials_enc",
            Self::TelegramBot => "token_enc",
        }
    }
}

/// One sealed value and the id it is bound to.
#[derive(Debug)]
pub struct Sealed {
    pub id: i64,
    pub value: Vec<u8>,
}

/// The next `limit` non-null values of `column` with an id above `after`, by id.
pub async fn sealed_batch(
    pool: &PgPool,
    column: SealedColumn,
    after: i64,
    limit: i64,
) -> Result<Vec<Sealed>> {
    match column {
        SealedColumn::UserTotp => {
            sqlx::query_as!(
                Sealed,
                r#"SELECT id, totp_secret_enc AS "value!" FROM users
                    WHERE id > $1 AND totp_secret_enc IS NOT NULL ORDER BY id LIMIT $2"#,
                after,
                limit
            )
            .fetch_all(pool)
            .await
        }
        SealedColumn::CiVariable => {
            sqlx::query_as!(
                Sealed,
                r#"SELECT id, value_enc AS "value!" FROM ci_variables
                    WHERE id > $1 ORDER BY id LIMIT $2"#,
                after,
                limit
            )
            .fetch_all(pool)
            .await
        }
        SealedColumn::CiScheduleVariable => {
            sqlx::query_as!(
                Sealed,
                r#"SELECT id, value_enc AS "value!" FROM ci_schedule_variables
                    WHERE id > $1 ORDER BY id LIMIT $2"#,
                after,
                limit
            )
            .fetch_all(pool)
            .await
        }
        SealedColumn::CiPipelineVariables => {
            sqlx::query_as!(
                Sealed,
                r#"SELECT id, variables_enc AS "value!" FROM ci_pipelines
                    WHERE id > $1 AND variables_enc IS NOT NULL ORDER BY id LIMIT $2"#,
                after,
                limit
            )
            .fetch_all(pool)
            .await
        }
        SealedColumn::CiPipelineRequestVariables => {
            sqlx::query_as!(
                Sealed,
                r#"SELECT id, variables_enc AS "value!" FROM ci_pipeline_requests
                    WHERE id > $1 AND variables_enc IS NOT NULL ORDER BY id LIMIT $2"#,
                after,
                limit
            )
            .fetch_all(pool)
            .await
        }
        SealedColumn::WebhookSecret => {
            sqlx::query_as!(
                Sealed,
                r#"SELECT id, secret_enc AS "value!" FROM webhooks
                    WHERE id > $1 AND secret_enc IS NOT NULL ORDER BY id LIMIT $2"#,
                after,
                limit
            )
            .fetch_all(pool)
            .await
        }
        SealedColumn::MirrorCredentials => {
            sqlx::query_as!(
                Sealed,
                r#"SELECT id, credentials_enc AS "value!" FROM mirrors
                    WHERE id > $1 AND credentials_enc IS NOT NULL ORDER BY id LIMIT $2"#,
                after,
                limit
            )
            .fetch_all(pool)
            .await
        }
        SealedColumn::TelegramBot => {
            sqlx::query_as!(
                Sealed,
                r#"SELECT id, token_enc AS "value!" FROM telegram_bot
                    WHERE id > $1 ORDER BY id LIMIT $2"#,
                after,
                limit
            )
            .fetch_all(pool)
            .await
        }
        SealedColumn::ImportCredentials => {
            sqlx::query_as!(
                Sealed,
                r#"SELECT id, credentials_enc AS "value!" FROM imports
                    WHERE id > $1 AND credentials_enc IS NOT NULL ORDER BY id LIMIT $2"#,
                after,
                limit
            )
            .fetch_all(pool)
            .await
        }
    }
}

/// Replaces `old` with `new` in one row; false when the row changed or disappeared.
pub async fn replace_sealed(
    pool: &PgPool,
    column: SealedColumn,
    id: i64,
    old: &[u8],
    new: &[u8],
) -> Result<bool> {
    let done =
        match column {
            SealedColumn::UserTotp => {
                sqlx::query!(
                    "UPDATE users SET totp_secret_enc=$3 WHERE id=$1 AND totp_secret_enc=$2",
                    id,
                    old,
                    new
                )
                .execute(pool)
                .await?
            }
            SealedColumn::CiVariable => {
                sqlx::query!(
                    "UPDATE ci_variables SET value_enc=$3 WHERE id=$1 AND value_enc=$2",
                    id,
                    old,
                    new
                )
                .execute(pool)
                .await?
            }
            SealedColumn::CiScheduleVariable => {
                sqlx::query!(
                    "UPDATE ci_schedule_variables SET value_enc=$3 WHERE id=$1 AND value_enc=$2",
                    id,
                    old,
                    new
                )
                .execute(pool)
                .await?
            }
            SealedColumn::CiPipelineVariables => {
                sqlx::query!(
                    "UPDATE ci_pipelines SET variables_enc=$3 WHERE id=$1 AND variables_enc=$2",
                    id,
                    old,
                    new
                )
                .execute(pool)
                .await?
            }
            SealedColumn::CiPipelineRequestVariables => sqlx::query!(
                "UPDATE ci_pipeline_requests SET variables_enc=$3 WHERE id=$1 AND variables_enc=$2",
                id,
                old,
                new
            )
            .execute(pool)
            .await?,
            SealedColumn::WebhookSecret => {
                sqlx::query!(
                    "UPDATE webhooks SET secret_enc=$3 WHERE id=$1 AND secret_enc=$2",
                    id,
                    old,
                    new
                )
                .execute(pool)
                .await?
            }
            SealedColumn::MirrorCredentials => {
                sqlx::query!(
                    "UPDATE mirrors SET credentials_enc=$3 WHERE id=$1 AND credentials_enc=$2",
                    id,
                    old,
                    new
                )
                .execute(pool)
                .await?
            }
            SealedColumn::TelegramBot => {
                sqlx::query!(
                    "UPDATE telegram_bot SET token_enc=$3 WHERE id=$1 AND token_enc=$2",
                    id,
                    old,
                    new
                )
                .execute(pool)
                .await?
            }
            SealedColumn::ImportCredentials => {
                sqlx::query!(
                    "UPDATE imports SET credentials_enc=$3 WHERE id=$1 AND credentials_enc=$2",
                    id,
                    old,
                    new
                )
                .execute(pool)
                .await?
            }
        };
    Ok(done.rows_affected() == 1)
}

/// A sealed address in a queued mail job (`email_changed`; associated data
/// `jobs:payload:<id>`, base64 in `payload.recipient`).
#[derive(Debug)]
pub struct SealedRecipient {
    pub id: i64,
    pub recipient: String,
}

/// The next `limit` mail jobs that carry a sealed recipient, in any state.
pub async fn sealed_recipients(
    pool: &PgPool,
    after: i64,
    limit: i64,
) -> Result<Vec<SealedRecipient>> {
    sqlx::query_as!(
        SealedRecipient,
        r#"SELECT id, payload->>'recipient' AS "recipient!" FROM jobs
            WHERE id > $1 AND kind = 'send_email' AND payload->>'event' = 'email_changed'
              AND jsonb_typeof(payload->'recipient') = 'string'
            ORDER BY id LIMIT $2"#,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

pub async fn replace_recipient(pool: &PgPool, id: i64, old: &str, new: &str) -> Result<bool> {
    let done = sqlx::query!(
        "UPDATE jobs SET payload = jsonb_set(payload, '{recipient}', to_jsonb($3::text))
            WHERE id=$1 AND payload->>'recipient' = $2",
        id,
        old,
        new
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// What a mail job derives its link token for (`MasterKey::{invite,reset,email}_token`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenPurpose {
    Invitation,
    PasswordReset,
    EmailChange,
}

/// A mail job not yet sent whose link token the worker derives from `nonce` with the
/// master key; the stored hash is bound to `target` (an invitation, a password reset, or
/// the user of an email change).
#[derive(Debug)]
pub struct PendingToken {
    pub job: i64,
    pub purpose: TokenPurpose,
    pub nonce: String,
    pub target: i64,
}

pub async fn pending_tokens(pool: &PgPool, after: i64, limit: i64) -> Result<Vec<PendingToken>> {
    let rows = sqlx::query!(
        r#"SELECT id, payload->>'event' AS "event!", payload->>'nonce' AS "nonce!",
                  coalesce(payload->>'invite_id', payload->>'reset_id', payload->>'user_id') AS target
            FROM jobs
            WHERE id > $1 AND kind = 'send_email' AND state <> 'completed'
              AND payload->>'event' IN ('invitation','reset','confirm_email')
              AND payload->>'nonce' IS NOT NULL
            ORDER BY id LIMIT $2"#,
        after,
        limit
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let purpose = match r.event.as_str() {
                "invitation" => TokenPurpose::Invitation,
                "reset" => TokenPurpose::PasswordReset,
                _ => TokenPurpose::EmailChange,
            };
            Some(PendingToken {
                job: r.id,
                purpose,
                nonce: r.nonce,
                target: r.target?.parse().ok()?,
            })
        })
        .collect())
}

/// Moves the stored token hash of a pending link from the old-key to the new-key
/// derivation; false when it holds neither (used, replaced or removed).
pub async fn rederive_token(
    pool: &PgPool,
    purpose: TokenPurpose,
    target: i64,
    old: &[u8],
    new: &[u8],
) -> Result<bool> {
    let done = match purpose {
        TokenPurpose::Invitation => {
            sqlx::query!(
                "UPDATE invitations SET token_hash=$3 WHERE id=$1 AND token_hash=$2",
                target,
                old,
                new
            )
            .execute(pool)
            .await?
        }
        TokenPurpose::PasswordReset => {
            sqlx::query!(
                "UPDATE password_resets SET token_hash=$3 WHERE id=$1 AND token_hash=$2",
                target,
                old,
                new
            )
            .execute(pool)
            .await?
        }
        TokenPurpose::EmailChange => {
            sqlx::query!(
                "UPDATE email_changes SET token_hash=$3 WHERE user_id=$1 AND token_hash=$2",
                target,
                old,
                new
            )
            .execute(pool)
            .await?
        }
    };
    Ok(done.rows_affected() == 1)
}

/// Every `bytea` column named `*_enc` in the public schema, as `table.column`.
pub async fn encrypted_columns(pool: &PgPool) -> Result<Vec<String>> {
    sqlx::query_scalar!(
        r#"SELECT table_name::text || '.' || column_name::text AS "name!"
            FROM information_schema.columns
            WHERE table_schema = 'public' AND data_type = 'bytea' AND column_name::text LIKE '%\_enc'
            ORDER BY 1"#
    )
    .fetch_all(pool)
    .await
}

/// Records a finished rotation in the audit log (no actor: the CLI runs on the host).
pub async fn audit_rotation(pool: &PgPool, details: serde_json::Value) -> Result<()> {
    let mut conn = pool.acquire().await?;
    crate::ci::audit(
        &mut conn,
        None::<i64>,
        "admin.rotate_key",
        "instance",
        0,
        details,
    )
    .await
}

/// Job queue gauges for the metrics endpoint. Each count uses a partial index.
#[derive(Debug, Default)]
pub struct QueueStats {
    pub queued_due: i64,
    pub running: i64,
    pub oldest_due_seconds: f64,
    pub search_backlog: i64,
}

pub async fn queue_stats(pool: &PgPool) -> Result<QueueStats> {
    sqlx::query_as!(
        QueueStats,
        r#"SELECT
            (SELECT count(*) FROM jobs WHERE state = 'queued' AND run_at <= now()) AS "queued_due!",
            (SELECT count(*) FROM jobs WHERE state = 'running') AS "running!",
            coalesce((SELECT extract(epoch FROM now() - min(run_at))::float8
                FROM jobs WHERE state = 'queued' AND run_at <= now()), 0) AS "oldest_due_seconds!",
            (SELECT count(*) FROM search_queue) AS "search_backlog!""#
    )
    .fetch_one(pool)
    .await
}

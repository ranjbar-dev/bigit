//! Realtime change events: the LISTEN side of the triggers in the notifications migration,
//! and the batched authorization lookups the event stream needs. One listener connection
//! serves a whole server process; per-event checks cover every subscriber in one query.
use secrecy::{ExposeSecret, SecretString};
use sqlx::{
    PgPool, Result,
    postgres::{PgListener, PgPoolOptions},
};

/// The channel the database triggers notify.
pub const CHANNEL: &str = "bigit_events";

/// A pool of one lazily opened connection reserved for LISTEN, so the listener never
/// takes a connection from the request pool.
pub fn listener_pool(url: &SecretString) -> Result<PgPool> {
    PgPoolOptions::new()
        .max_connections(1)
        .connect_lazy(url.expose_secret())
}

pub struct Listener(PgListener);

impl Listener {
    pub async fn connect(pool: &PgPool) -> Result<Self> {
        let mut listener = PgListener::connect_with(pool).await?;
        listener.listen(CHANNEL).await?;
        Ok(Self(listener))
    }

    /// The next payload. `Ok(None)` means the connection was lost and has been
    /// re-established: anything notified in between is lost.
    pub async fn next(&mut self) -> Result<Option<String>> {
        Ok(self.0.try_recv().await?.map(|n| n.payload().to_owned()))
    }
}

/// The users among `users` who can currently read the issue or merge request.
pub async fn readers(pool: &PgPool, kind: &str, target: i64, users: &[i64]) -> Result<Vec<i64>> {
    if matches!(kind, "pipeline" | "job") {
        return crate::ci::event_readers(pool, kind, target, users).await;
    }
    if kind == "project_pipelines" {
        return sqlx::query_scalar!(
            r#"SELECT x.u AS "u!" FROM unnest($2::bigint[]) AS x(u) WHERE ci_project_visible(x.u,$1)"#,
            target,
            users
        )
        .fetch_all(pool)
        .await;
    }
    if kind == "board" {
        return sqlx::query_scalar!(
            r#"SELECT x.u AS "u!" FROM unnest($2::bigint[]) AS x(u)
            JOIN users usr ON usr.id=x.u AND usr.state='active'
            WHERE board_visible(x.u,$1)"#,
            target,
            users
        )
        .fetch_all(pool)
        .await;
    }
    sqlx::query_scalar!(
        r#"SELECT x.u AS "u!" FROM unnest($3::bigint[]) AS x(u)
        JOIN users usr ON usr.id=x.u AND usr.state='active'
        WHERE noteable_visible(x.u,$1,$2)"#,
        kind,
        target,
        users
    )
    .fetch_all(pool)
    .await
}

/// The sessions among `sessions` that are no longer usable (revoked, expired, idle past
/// the limit, or the account is not active).
pub async fn ended_sessions(pool: &PgPool, sessions: &[i64]) -> Result<Vec<i64>> {
    let idle = crate::identity::idle_days()?;
    sqlx::query_scalar!(
        r#"SELECT x.id AS "id!" FROM unnest($1::bigint[]) AS x(id)
        WHERE NOT EXISTS (
            SELECT 1 FROM sessions s JOIN users u ON u.id=s.user_id
            WHERE s.id=x.id AND s.revoked_at IS NULL AND s.expires_at>now()
            AND s.last_seen_at>now()-make_interval(days => $2) AND u.state='active'
        )"#,
        sessions,
        idle
    )
    .fetch_all(pool)
    .await
}

/// The targets among `targets` (issue or merge request ids) that `user` can read.
pub async fn readable(pool: &PgPool, user: i64, kind: &str, targets: &[i64]) -> Result<Vec<i64>> {
    if matches!(kind, "pipeline" | "job") {
        return crate::ci::event_readable(pool, user, kind, targets).await;
    }
    if kind == "project_pipelines" {
        return sqlx::query_scalar!(
            r#"SELECT x.id AS "id!" FROM unnest($2::bigint[]) AS x(id) WHERE ci_project_visible($1,x.id)"#,
            user,
            targets
        )
        .fetch_all(pool)
        .await;
    }
    if kind == "board" {
        return sqlx::query_scalar!(
            r#"SELECT x.id AS "id!" FROM unnest($2::bigint[]) AS x(id) WHERE board_visible($1,x.id)"#,
            user,
            targets
        )
        .fetch_all(pool)
        .await;
    }
    sqlx::query_scalar!(
        r#"SELECT x.id AS "id!" FROM unnest($3::bigint[]) AS x(id)
        WHERE noteable_visible($1,$2,x.id)"#,
        user,
        kind,
        targets
    )
    .fetch_all(pool)
    .await
}

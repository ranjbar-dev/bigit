//! The audit log's hash chain (SECURITY.md §9): verification, its last result, export and
//! pruning.
//!
//! Every row stores `row_hash = SHA256(prev_hash || canonical_json(row))`, computed by the
//! `chain_event` trigger with the session time zone set to UTC. Verification recomputes the
//! hash of every row in keyset batches and checks that each `prev_hash` is the previous
//! row's `row_hash`. The first row links to 32 zero bytes, or, after a prune, to the anchor
//! recorded in the newest `audit.pruned` event.
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Result};

/// Takes the audit log's insert lock (the `audit_guard` trigger's transaction-level
/// advisory lock, which serializes the hash chain) now instead of at the first audit
/// insert. Lock order rule (DECISIONS.md): a transaction that writes an audit event and
/// locks or updates a `users` or `sessions` row takes this lock first. Otherwise it can
/// hold the user row while it waits for the chain, while another transaction holds the
/// chain and waits for that row (an audit insert's `actor_id` key check, or a later
/// update): a deadlock. The trigger takes the lock again later; that is free.
pub(crate) async fn lock(db: &mut PgConnection) -> Result<()> {
    sqlx::query_scalar!(r#"SELECT 1 AS "locked!" FROM pg_advisory_xact_lock(221917082)"#)
        .fetch_one(db)
        .await?;
    Ok(())
}

/// The `prev_hash` of the very first event.
const GENESIS: [u8; 32] = [0; 32];
/// `instance_settings` key of the last verification result.
const STATUS_KEY: &str = "audit_chain";

/// The result of one verification run.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Verification {
    /// Events checked.
    pub events: i64,
    /// Events whose hash or link does not verify.
    pub broken: i64,
    /// The first event that does not verify.
    pub first_broken_id: Option<i64>,
    /// The newest event checked.
    pub last_id: Option<i64>,
}

impl Verification {
    pub fn intact(&self) -> bool {
        self.broken == 0
    }

    fn to_json(&self) -> Value {
        json!({
            "events": self.events,
            "broken": self.broken,
            "first_broken_id": self.first_broken_id,
            "last_id": self.last_id,
        })
    }

    fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            events: v["events"].as_i64()?,
            broken: v["broken"].as_i64()?,
            first_broken_id: v["first_broken_id"].as_i64(),
            last_id: v["last_id"].as_i64(),
        })
    }
}

/// The last recorded verification and when it ran (RFC 3339, UTC).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub checked_at: String,
    pub result: Verification,
}

/// Recomputes the whole chain, `batch` events per query.
pub async fn verify(pool: &PgPool, batch: i64) -> Result<Verification> {
    let anchor = sqlx::query_scalar!(
        r#"SELECT decode(details->>'anchor','hex') AS "anchor!" FROM audit_events
 WHERE action='audit.pruned' AND details->>'anchor' ~ '^[0-9a-f]{64}$' ORDER BY id DESC LIMIT 1"#
    )
    .fetch_optional(pool)
    .await?;
    let mut out = Verification::default();
    let mut after = 0_i64;
    let mut previous: Option<Vec<u8>> = None;
    loop {
        // The trigger hashed the row's JSON with the time zone set to UTC; so must we.
        let mut tx = pool.begin().await?;
        sqlx::query_scalar!(r#"SELECT set_config('timezone','UTC',true) AS "tz!""#)
            .fetch_one(&mut *tx)
            .await?;
        let rows = sqlx::query!(
            r#"SELECT id,prev_hash,row_hash,
 public.digest(prev_hash || convert_to((to_jsonb(a) - 'prev_hash' - 'row_hash')::text,'UTF8'),'sha256') AS "computed!"
 FROM audit_events a WHERE id>$1 ORDER BY id LIMIT $2"#,
            after,
            batch
        )
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        for row in &rows {
            let linked = match &previous {
                Some(hash) => row.prev_hash == *hash,
                None => row.prev_hash == GENESIS || anchor.as_ref() == Some(&row.prev_hash),
            };
            if !linked || row.computed != row.row_hash {
                out.broken += 1;
                out.first_broken_id.get_or_insert(row.id);
            }
            out.events += 1;
            after = row.id;
            previous = Some(row.row_hash.clone());
        }
        if (rows.len() as i64) < batch {
            break;
        }
    }
    out.last_id = (after > 0).then_some(after);
    Ok(out)
}

/// Stores `result` as the latest verification.
pub async fn record(pool: &PgPool, result: &Verification) -> Result<()> {
    let value = result.to_json();
    sqlx::query!(
        "INSERT INTO instance_settings(key,value) VALUES($1,$2)
 ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=now()",
        STATUS_KEY,
        value
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The latest recorded verification, if any ran.
pub async fn status(pool: &PgPool) -> Result<Option<Status>> {
    let Some(row) = sqlx::query!(
        r#"SELECT value,to_char(updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "checked_at!"
 FROM instance_settings WHERE key=$1"#,
        STATUS_KEY
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let result = Verification::from_json(&row.value)
        .ok_or_else(|| sqlx::Error::Decode("invalid audit chain status".into()))?;
    Ok(Some(Status {
        checked_at: row.checked_at,
        result,
    }))
}

/// Whether no verification was recorded in the last `seconds`.
pub async fn due(pool: &PgPool, seconds: f64) -> Result<bool> {
    sqlx::query_scalar!(
        r#"SELECT NOT EXISTS(SELECT FROM instance_settings
 WHERE key=$1 AND updated_at > now() - make_interval(secs => $2)) AS "due!""#,
        STATUS_KEY,
        seconds
    )
    .fetch_one(pool)
    .await
}

/// One exported event with every stored column (hashes in hex), as JSON.
pub async fn export(pool: &PgPool, after: i64, before: f64, limit: i64) -> Result<Vec<Value>> {
    let mut tx = pool.begin().await?;
    sqlx::query_scalar!(r#"SELECT set_config('timezone','UTC',true) AS "tz!""#)
        .fetch_one(&mut *tx)
        .await?;
    let rows = sqlx::query_scalar!(
        r#"SELECT jsonb_set(jsonb_set(to_jsonb(a),'{prev_hash}',to_jsonb(encode(prev_hash,'hex'))),
 '{row_hash}',to_jsonb(encode(row_hash,'hex'))) AS "event!"
 FROM audit_events a WHERE id>$1 AND occurred_at<to_timestamp($2) ORDER BY id LIMIT $3"#,
        after,
        before,
        limit
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows)
}

/// The result of a prune.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pruned {
    pub deleted: i64,
    /// The first event kept, whose `prev_hash` became the chain's anchor.
    pub first_kept: Option<i64>,
}

/// Deletes the events that occurred before `before` (a Unix time). Needs the owner role: the
/// `audit_guard` trigger rejects deletes, so it is disabled for this transaction only. The
/// prune itself is recorded as an `audit.pruned` event that carries the anchor (the
/// `prev_hash` of the first event kept), so the shortened chain still verifies and a gap
/// without such an event does not.
pub async fn prune(owner: &PgPool, before: f64) -> Result<Pruned> {
    let mut tx = owner.begin().await?;
    // ACCESS EXCLUSIVE: no event can be written while the guard is off.
    sqlx::query!("ALTER TABLE audit_events DISABLE TRIGGER audit_guard")
        .execute(&mut *tx)
        .await?;
    let first_kept = sqlx::query_scalar!(
        "SELECT min(id) FROM audit_events WHERE occurred_at >= to_timestamp($1)",
        before
    )
    .fetch_one(&mut *tx)
    .await?;
    let anchor = sqlx::query_scalar!(
        r#"SELECT encode(prev_hash,'hex') AS "anchor!" FROM audit_events WHERE id=$1"#,
        first_kept
    )
    .fetch_optional(&mut *tx)
    .await?;
    let deleted = sqlx::query!(
        "DELETE FROM audit_events WHERE $1::bigint IS NULL OR id < $1",
        first_kept
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    sqlx::query!("ALTER TABLE audit_events ENABLE TRIGGER audit_guard")
        .execute(&mut *tx)
        .await?;
    let deleted = i64::try_from(deleted).unwrap_or(i64::MAX);
    sqlx::query!(
        "INSERT INTO audit_events(action,entity_type,details)
 VALUES('audit.pruned','audit_event',jsonb_build_object('deleted',$1::bigint,'first_kept',$2::bigint,'anchor',$3::text,'before',to_timestamp($4)))",
        deleted,
        first_kept,
        anchor,
        before
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Pruned {
        deleted,
        first_kept,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn add(pool: &PgPool, action: &str) {
        sqlx::query!(
            "INSERT INTO audit_events(action,entity_type,details) VALUES($1,'test','{\"n\":1}')",
            action
        )
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn intact_chain_verifies_across_batches(pool: PgPool) {
        for n in 0..7 {
            add(&pool, &format!("test.event_{n}")).await;
        }
        let total = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM audit_events"#)
            .fetch_one(&pool)
            .await
            .unwrap();
        // A batch size that splits the chain checks the links between batches too.
        let result = verify(&pool, 3).await.unwrap();
        assert_eq!(result.events, total);
        assert!(result.intact(), "{result:?}");
        assert!(due(&pool, 3600.0).await.unwrap());
        record(&pool, &result).await.unwrap();
        assert!(!due(&pool, 3600.0).await.unwrap());
        let status = status(&pool).await.unwrap().unwrap();
        assert_eq!(status.result, result);
        assert!(status.checked_at.ends_with('Z'));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn tampered_and_deleted_events_are_reported(pool: PgPool) {
        for n in 0..5 {
            add(&pool, &format!("test.event_{n}")).await;
        }
        let ids = sqlx::query_scalar!("SELECT id FROM audit_events ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
        // The test role owns the table, so it can switch the guard off, as an attacker
        // with the owner role could.
        let mut tx = pool.begin().await.unwrap();
        sqlx::query!("ALTER TABLE audit_events DISABLE TRIGGER audit_guard")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query!(
            "UPDATE audit_events SET details='{\"n\":2}' WHERE id=$1",
            ids[2]
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let result = verify(&pool, 100).await.unwrap();
        assert_eq!(result.first_broken_id, Some(ids[2]));
        assert_eq!(result.broken, 1);

        // Deleting a middle event breaks the link of the next one; deleting the oldest
        // events without a prune record breaks the first link.
        let mut tx = pool.begin().await.unwrap();
        sqlx::query!("ALTER TABLE audit_events DISABLE TRIGGER audit_guard")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query!(
            "UPDATE audit_events SET details='{\"n\":1}' WHERE id=$1",
            ids[2]
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query!("DELETE FROM audit_events WHERE id=$1", ids[0])
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let result = verify(&pool, 100).await.unwrap();
        assert_eq!(result.first_broken_id, Some(ids[1]));
        assert_eq!(result.broken, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn prune_keeps_a_verifiable_chain_and_exports_first(pool: PgPool) {
        for n in 0..4 {
            add(&pool, &format!("test.old_{n}")).await;
        }
        sqlx::query!("SELECT pg_sleep(0.05)")
            .execute(&pool)
            .await
            .unwrap();
        let cutoff =
            sqlx::query_scalar!(r#"SELECT extract(epoch FROM clock_timestamp())::float8 AS "t!""#)
                .fetch_one(&pool)
                .await
                .unwrap();
        for n in 0..3 {
            add(&pool, &format!("test.new_{n}")).await;
        }
        let old = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM audit_events WHERE occurred_at < to_timestamp($1)"#,
            cutoff
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let exported = export(&pool, 0, cutoff, 1000).await.unwrap();
        assert_eq!(exported.len() as i64, old);
        assert!(
            exported
                .iter()
                .all(|e| e["row_hash"].as_str().is_some_and(|h| h.len() == 64))
        );

        let pruned = prune(&pool, cutoff).await.unwrap();
        assert_eq!(pruned.deleted, old);
        let result = verify(&pool, 2).await.unwrap();
        assert!(result.intact(), "{result:?}");
        // The guard is back on.
        assert!(
            sqlx::query!("DELETE FROM audit_events")
                .execute(&pool)
                .await
                .is_err()
        );
        let event =
            sqlx::query_scalar!("SELECT details FROM audit_events WHERE action='audit.pruned'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(event["deleted"], old);
        // Pruning everything leaves only the prune record, linked to the genesis hash.
        let now = sqlx::query_scalar!(
            r#"SELECT extract(epoch FROM clock_timestamp())::float8 + 1 AS "t!""#
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        prune(&pool, now).await.unwrap();
        let result = verify(&pool, 10).await.unwrap();
        assert_eq!(result.events, 1);
        assert!(result.intact(), "{result:?}");
    }
}

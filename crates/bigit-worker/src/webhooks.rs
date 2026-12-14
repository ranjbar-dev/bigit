//! Webhook fan-out and delivery (HOOK-1).
//!
//! * `webhook_event`: one per change (queued by `webhook_enqueue` in the change's
//!   transaction). Builds the payload once and writes a pending delivery plus a
//!   `deliver_webhook` job for every executable hook that wants it; the delivery row is
//!   unique per (hook, event job), so a retried fan-out never duplicates a delivery.
//! * `deliver_webhook`: signs and sends one delivery through `SafeClient`, records the
//!   attempt (one log row per attempt), updates the hook's failure state, and queues the
//!   next attempt with GitLab's backoff when the failure is retryable.
use crate::Worker;
use bigit_core::net::{self, Allowlist, SafeClient, client, target};
use bigit_core::webhooks::{self as rules, Event, Strategy, headers};
use bigit_db::{Job, webhooks as db};
use secrecy::{ExposeSecret, SecretBox};
use serde_json::{Map, Value, json};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Request bodies above this are not sent (and not stored).
const MAX_BODY: usize = 4 * 1024 * 1024;
/// Response bytes kept in the log.
const MAX_EXCERPT: usize = 16 * 1024;
/// The only response headers logged for a destination reachable only through the
/// allowlist (WH-1).
const SAFE_HEADERS: [&str; 3] = ["content-type", "content-length", "date"];

/// The first `MAX_EXCERPT` bytes of a response, as text.
fn excerpt(body: &[u8]) -> String {
    let cut = &body[..body.len().min(MAX_EXCERPT)];
    let mut text = String::from_utf8_lossy(cut).into_owned();
    while text.len() > MAX_EXCERPT {
        text.pop();
    }
    text
}
/// Deliveries per hook per minute before attempts are postponed.
const PER_HOOK_PER_MINUTE: u32 = 120;
/// Delivery log retention.
pub(crate) const RETENTION_DAYS: i32 = 7;

/// The client every delivery uses (TLS roots: Mozilla's plus `BIGIT__WEBHOOK_CA_FILE`).
pub(crate) fn client() -> anyhow::Result<SafeClient> {
    let extra = match std::env::var_os("BIGIT__WEBHOOK_CA_FILE") {
        Some(path) => std::fs::read(path)?,
        None => Vec::new(),
    };
    Ok(
        SafeClient::new(Allowlist::default(), client::Limits::default(), &extra)?
            .with_user_agent(concat!("BiGit-Webhook/", env!("CARGO_PKG_VERSION"))),
    )
}

fn urls() -> db::Urls {
    db::Urls::from_origin(&bigit_mail::origin())
}

impl Worker {
    /// The instance allowlist: environment plus the administrator's list.
    async fn allowlist(&self) -> anyhow::Result<Allowlist> {
        let env = net::env_allowlist()?;
        let stored = db::outbound_allowlist(&self.pool).await?;
        Ok(env.merged(&Allowlist::parse(stored.iter().map(String::as_str))?))
    }

    pub(crate) async fn webhook_event(&self, job: &Job) -> anyhow::Result<()> {
        let data = &job.payload;
        let (Some(project), Some(event)) = (data["project_id"].as_i64(), data["event"].as_str())
        else {
            anyhow::bail!("invalid webhook event");
        };
        let targets = db::targets(&self.pool, project, event).await?;
        if targets.is_empty() {
            return Ok(());
        }
        let Some(payload) = db::event_payload(&self.pool, &urls(), data).await? else {
            return Ok(());
        };
        let body = serde_json::to_string(&payload)?;
        let branch = data["push"]["ref"]
            .as_str()
            .and_then(|r| r.strip_prefix("refs/heads/"));
        for t in targets {
            if event == Event::Push.field()
                && let Some(branch) = branch
            {
                let strategy =
                    Strategy::parse(&t.branch_filter_strategy).unwrap_or(Strategy::Wildcard);
                if !rules::branch_matches(strategy, &t.push_events_branch_filter, branch) {
                    continue;
                }
            }
            let uuid = uuid::Uuid::new_v4().to_string();
            let delivery = db::NewDelivery {
                webhook_id: t.id,
                delivery_uuid: &uuid,
                event,
                trigger: "event",
                attempt: 1,
                source_job_id: Some(job.id),
                url: &t.url,
                body: &body,
                delay: 0,
            };
            let mut tx = self.pool.begin().await?;
            if body.len() > MAX_BODY {
                let small = db::NewDelivery {
                    body: "",
                    ..delivery
                };
                db::record_refused(&mut tx, &small, "payload_too_large").await?;
            } else {
                db::queue_delivery(&mut tx, &delivery).await?;
            }
            tx.commit().await?;
        }
        Ok(())
    }

    pub(crate) async fn deliver_webhook(&self, job: &Job) -> anyhow::Result<()> {
        let Some(id) = job.payload["delivery_id"].as_i64() else {
            anyhow::bail!("invalid delivery");
        };
        let Some(d) = db::pending(&self.pool, id).await? else {
            return Ok(());
        };
        if d.status != "pending" {
            return Ok(());
        }
        let test = d.trigger == "test";
        let empty = json!({});
        let skipped = |class: &'static str| db::Outcome {
            url: &d.url,
            request_headers: &empty,
            success: false,
            response_status: None,
            response_headers: None,
            response_body_excerpt: None,
            error_class: Some(class),
            duration_ms: None,
            counts: false,
            pause_after: None,
        };
        if !test {
            if !d.active || d.recent_failures >= rules::PERMANENT_THRESHOLD {
                db::finish(&self.pool, id, &skipped("hook_disabled")).await?;
                return Ok(());
            }
            if d.paused {
                db::finish(&self.pool, id, &skipped("hook_paused")).await?;
                return Ok(());
            }
        }
        let key = bigit_crypto::digest(&format!("webhook-delivery|{}", d.webhook_id));
        let window = bigit_db::identity::throttle(
            &self.pool,
            &format!("{key:x?}"),
            bigit_db::identity::Limit {
                max: PER_HOOK_PER_MINUTE,
                window_seconds: 60,
            },
        )
        .await?;
        if !window.allowed {
            db::finish(&self.pool, id, &skipped("rate_limited")).await?;
            self.retry(&d).await?;
            return Ok(());
        }
        let Some(sealed) = &d.secret_enc else {
            db::finish(&self.pool, id, &skipped("hook_disabled")).await?;
            return Ok(());
        };
        let secret = SecretBox::new(Box::new(self.key.open_column(
            "webhooks",
            "secret_enc",
            d.webhook_id,
            sealed,
        )?));
        let event = Event::parse(&d.event).ok_or_else(|| anyhow::anyhow!("invalid event"))?;
        let timestamp = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?;
        let body = d.body.as_bytes();
        let signature = format!(
            "sha256={}",
            rules::hex(&bigit_crypto::hmac_sha256(secret.expose_secret(), body)?)
        );
        let v2 = format!(
            "t={timestamp},sha256={}",
            rules::hex(&bigit_crypto::hmac_sha256(
                secret.expose_secret(),
                &rules::signed_v2(timestamp, &d.delivery_uuid, body)
            )?)
        );
        drop(secret);
        let plain: [(&str, String); 5] = [
            ("content-type", "application/json".into()),
            (headers::EVENT, event.header().into()),
            (headers::DELIVERY, d.delivery_uuid.clone()),
            (headers::TIMESTAMP, timestamp.to_string()),
            (headers::HOOK_ID, d.webhook_id.to_string()),
        ];
        // The log keeps every header except the signatures' values.
        let mut logged = Map::new();
        for (name, value) in &plain {
            logged.insert((*name).into(), Value::String(value.clone()));
        }
        logged.insert(headers::SIGNATURE.into(), "[REDACTED]".into());
        logged.insert(headers::SIGNATURE_V2.into(), "[REDACTED]".into());
        let logged = Value::Object(logged);

        let started = Instant::now();
        let sent = async {
            let url = target::parse(&d.url).map_err(client::Error::Url)?;
            let mut request = client::Request::post(url, d.body.clone());
            for (name, value) in &plain {
                request = request.header(name, value)?;
            }
            request = request
                .header(headers::SIGNATURE, &signature)?
                .header(headers::SIGNATURE_V2, &v2)?;
            let http = self.http.with_allowlist(
                self.allowlist()
                    .await
                    .map_err(|_| client::Error::Blocked("allowlist"))?,
            );
            http.send(request).await
        }
        .await;
        let duration = i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX);
        let (success, status, response_headers, excerpt, class) = match &sent {
            Ok(r) => {
                let ok = (200..300).contains(&r.status);
                // A destination reachable only through the administrator's allowlist is an
                // internal service: its answer is not logged (the hook's owners would read
                // it), only its status and a few harmless headers.
                let public = target::public_destination(&r.url, r.remote);
                let headers: Map<String, Value> = r
                    .headers
                    .iter()
                    .filter(|(k, _)| {
                        public || SAFE_HEADERS.iter().any(|s| k.eq_ignore_ascii_case(s))
                    })
                    .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                    .collect();
                (
                    ok,
                    Some(i32::from(r.status)),
                    Some(Value::Object(headers)),
                    public.then(|| excerpt(&r.body)),
                    (!ok).then_some("http_status"),
                )
            }
            Err(e) => (false, None, None, None, Some(e.class())),
        };
        let failures = if success {
            0
        } else {
            d.recent_failures.saturating_add(1)
        };
        let outcome = db::Outcome {
            url: &d.url,
            request_headers: &logged,
            success,
            response_status: status,
            response_headers: response_headers.as_ref(),
            response_body_excerpt: excerpt.as_deref(),
            error_class: class,
            duration_ms: Some(duration),
            // A failed test does not count against the hook; a successful one re-enables it.
            counts: !test || success,
            pause_after: if success {
                None
            } else {
                rules::pause_seconds(failures)
            },
        };
        if !db::finish(&self.pool, id, &outcome).await? {
            return Ok(());
        }
        if let Some(class) = class
            && !test
            && rules::retryable(class, status.and_then(|s| u16::try_from(s).ok()))
        {
            self.retry(&d).await?;
        }
        Ok(())
    }

    /// Queue the next attempt of an event or retry delivery (same body and delivery id).
    async fn retry(&self, d: &db::Pending) -> anyhow::Result<()> {
        if !matches!(d.trigger.as_str(), "event" | "retry") {
            return Ok(());
        }
        let Some(delay) = rules::retry_delay(d.attempt) else {
            return Ok(());
        };
        let mut tx = self.pool.begin().await?;
        db::queue_delivery(
            &mut tx,
            &db::NewDelivery {
                webhook_id: d.webhook_id,
                delivery_uuid: &d.delivery_uuid,
                event: &d.event,
                trigger: "retry",
                attempt: d.attempt + 1,
                source_job_id: None,
                url: &d.url,
                body: &d.body,
                delay,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Deletes delivery log rows past the retention, in batches.
    pub(crate) async fn prune_deliveries(&self) -> anyhow::Result<u64> {
        let mut total = 0;
        loop {
            let n = db::prune(&self.pool, RETENTION_DAYS, 1000).await?;
            total += n;
            if n < 1000 {
                return Ok(total);
            }
        }
    }
}

#[cfg(test)]
mod unit {
    #[test]
    fn excerpt_is_capped() {
        assert_eq!(super::excerpt(b"aa"), "aa");
        let big = vec![b'x'; 40 * 1024];
        assert_eq!(super::excerpt(&big).len(), super::MAX_EXCERPT);
        // A multi-byte character cut by the cap does not push the text past it.
        let mut odd = vec![b'x'; super::MAX_EXCERPT - 1];
        odd.extend("é".as_bytes());
        assert!(super::excerpt(&odd).len() <= super::MAX_EXCERPT);
    }
}

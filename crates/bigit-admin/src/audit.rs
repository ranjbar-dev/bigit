//! `audit-verify`, `audit-export` and `audit-prune` (SECURITY.md §9, docs/admin/BACKUP.md).
use anyhow::{Context, Result, ensure};
use bigit_db::{PgPool, audit_chain};
use std::io::Write;

/// Events per query.
const BATCH: i64 = 5000;
/// Exit status of `audit-verify` when the chain is broken.
pub const EXIT_BROKEN: i32 = 6;

/// Parses `--before YYYY-MM-DD` into the Unix time of that day's 00:00 UTC.
pub fn parse_before(args: &[String], usage: &str) -> Result<f64> {
    let [flag, date] = args else {
        anyhow::bail!("usage: {usage}");
    };
    ensure!(flag == "--before", "usage: {usage}");
    let days = civil_days(date).context("--before takes a date YYYY-MM-DD")?;
    Ok((days * 86_400) as f64)
}

/// Days since 1970-01-01 of a proleptic Gregorian `YYYY-MM-DD` date.
fn civil_days(date: &str) -> Option<i64> {
    let b = date.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |s: &str| -> Option<i64> {
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())
            .flatten()
    };
    let (y, m, d) = (num(&date[..4])?, num(&date[5..7])?, num(&date[8..])?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let month_days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1970..=9999).contains(&y)
        || !(1..=12).contains(&m)
        || d < 1
        || d > month_days[(m - 1) as usize]
    {
        return None;
    }
    // Howard Hinnant's days_from_civil.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// Verifies the chain now and records the result for the admin health page.
pub async fn verify(pool: &PgPool) -> Result<bool> {
    let result = audit_chain::verify(pool, BATCH)
        .await
        .ok()
        .context("could not read the audit log")?;
    audit_chain::record(pool, &result)
        .await
        .ok()
        .context("could not record the result")?;
    if result.intact() {
        println!("audit chain intact: {} events", result.events);
    } else {
        println!(
            "audit chain BROKEN: {} of {} events do not verify, first at id {}",
            result.broken,
            result.events,
            result.first_broken_id.unwrap_or_default()
        );
    }
    Ok(result.intact())
}

/// Writes every event before `before` to `out` as JSON lines (all columns, hashes in hex).
pub async fn export(pool: &PgPool, before: f64, mut out: impl Write) -> Result<u64> {
    let mut after = 0;
    let mut n = 0_u64;
    loop {
        let rows = audit_chain::export(pool, after, before, BATCH)
            .await
            .ok()
            .context("could not read the audit log")?;
        for row in &rows {
            serde_json::to_writer(&mut out, row)?;
            out.write_all(b"\n")?;
            after = row["id"].as_i64().context("event without id")?;
            n += 1;
        }
        if (rows.len() as i64) < BATCH {
            break;
        }
    }
    out.flush()?;
    Ok(n)
}

/// Deletes the events before `before` with the owner role, after checking that the chain is
/// intact (a broken chain must be investigated, not pruned away).
pub async fn prune(owner: &PgPool, before: f64) -> Result<()> {
    let result = audit_chain::verify(owner, BATCH)
        .await
        .ok()
        .context("could not read the audit log")?;
    ensure!(
        result.intact(),
        "the audit chain is broken at id {}; refusing to prune",
        result.first_broken_id.unwrap_or_default()
    );
    let pruned = audit_chain::prune(owner, before).await.ok().context(
        "could not prune the audit log (this needs the owner role: BIGIT__OWNER_URL_FILE)",
    )?;
    println!(
        "pruned {} audit events; the chain now starts at id {}",
        pruned.deleted,
        pruned
            .first_kept
            .map_or_else(|| "(the prune record)".to_owned(), |id| id.to_string())
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(civil_days("1970-01-01"), Some(0));
        assert_eq!(civil_days("2000-03-01"), Some(11_017));
        assert_eq!(civil_days("2026-12-14"), Some(20_801));
        assert_eq!(civil_days("2024-02-29"), Some(19_782));
        for bad in [
            "2023-02-29",
            "2026-13-01",
            "2026-00-10",
            "2026-1-01",
            "1969-12-31",
            "+026-12-14",
            "2026-12-14T00:00:00Z",
            "",
        ] {
            assert_eq!(civil_days(bad), None, "{bad}");
        }
        let args = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            parse_before(&args(&["--before", "1970-01-02"]), "u").unwrap(),
            86_400.0
        );
        assert!(parse_before(&args(&["--after", "1970-01-02"]), "u").is_err());
        assert!(parse_before(&args(&["--before"]), "u").is_err());
    }

    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn verify_export_and_prune(pool: PgPool) {
        for n in 0..3 {
            sqlx::query!(
                "INSERT INTO audit_events(action,entity_type) VALUES($1,'test')",
                format!("test.e{n}")
            )
            .execute(&pool)
            .await
            .unwrap();
        }
        assert!(verify(&pool).await.unwrap());
        let mut buf = Vec::new();
        let n = export(&pool, 4.0e9, &mut buf).await.unwrap();
        let lines = String::from_utf8(buf).unwrap();
        assert_eq!(lines.lines().count() as u64, n);
        assert!(n >= 3);
        assert!(
            lines
                .lines()
                .all(|l| serde_json::from_str::<serde_json::Value>(l).is_ok())
        );
        prune(&pool, 4.0e9).await.unwrap();
        assert!(verify(&pool).await.unwrap());
    }
}

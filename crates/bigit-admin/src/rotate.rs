//! `bigit-admin rotate-key --old FILE --new FILE [--check]`: re-seals every value sealed
//! with the old master key under the new one (docs/admin/KEY_ROTATION.md).
//!
//! Covered: every sealed column ([`SealedColumn::ALL`]), sealed recipients in queued mail
//! jobs, and the stored hashes of links that queued (unsent) mails derive from the key.
//! Each row is updated on its own with a compare-and-swap, so the command can be stopped
//! and run again at any time: values already under the new key are skipped. A value that
//! neither key opens is reported and left alone.
use anyhow::{Context, Result, bail, ensure};
use bigit_crypto::{MasterKey, digest};
use bigit_db::{
    PgPool,
    ops::{self, SealedColumn, TokenPurpose},
};
use secrecy::{ExposeSecret, SecretSlice};
use std::path::PathBuf;

const USAGE: &str = "usage: bigit-admin rotate-key --old FILE --new FILE [--check]";
const BATCH: i64 = 500;

/// Exit status when `--check` finds values still sealed with the old key.
pub const EXIT_REMAINING: i32 = 3;
/// Exit status when a value opens with neither key.
pub const EXIT_UNREADABLE: i32 = 4;

#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub old: PathBuf,
    pub new: PathBuf,
    pub check: bool,
}

pub fn parse(args: &[String]) -> Result<Options> {
    let (mut old, mut new, mut check) = (None, None, false);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--old" if old.is_none() => old = it.next().cloned(),
            "--new" if new.is_none() => new = it.next().cloned(),
            "--check" if !check => check = true,
            _ => bail!(USAGE),
        }
    }
    match (old, new) {
        (Some(old), Some(new)) if !old.is_empty() && !new.is_empty() => Ok(Options {
            old: old.into(),
            new: new.into(),
            check,
        }),
        _ => bail!(USAGE),
    }
}

/// Reads both key files and refuses identical keys.
pub fn load_keys(options: &Options) -> Result<(MasterKey, MasterKey)> {
    let old = MasterKey::read_file(&options.old)
        .ok()
        .context("cannot read the old key (32 bytes)")?;
    let new = MasterKey::read_file(&options.new)
        .ok()
        .context("cannot read the new key (32 bytes)")?;
    ensure!(!old.same_key(&new), "the old and new keys are identical");
    Ok((old, new))
}

/// Counts for one kind of value.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Tally {
    /// Already sealed with (or derived from) the new key.
    pub current: u64,
    /// Re-sealed now (or, with `--check`, still sealed with the old key).
    pub rotated: u64,
    /// Changed by someone else between read and write (they wrote with the new key).
    pub changed: u64,
    /// Opens with neither key.
    pub unreadable: u64,
}

#[derive(Debug, Default)]
pub struct Report {
    pub columns: Vec<(SealedColumn, Tally)>,
    pub recipients: Tally,
    pub links: Tally,
}

impl Report {
    pub fn rotated(&self) -> u64 {
        self.all().map(|t| t.rotated).sum()
    }
    /// Sealed values (columns and mail recipients) rotated, or still on the old key.
    pub fn sealed_rotated(&self) -> u64 {
        self.columns.iter().map(|(_, t)| t.rotated).sum::<u64>() + self.recipients.rotated
    }
    pub fn unreadable(&self) -> u64 {
        self.all().map(|t| t.unreadable).sum()
    }
    fn all(&self) -> impl Iterator<Item = &Tally> {
        self.columns
            .iter()
            .map(|(_, t)| t)
            .chain([&self.recipients, &self.links])
    }
    pub fn print(&self, check: bool) {
        let verb = if check { "old key" } else { "re-sealed" };
        for (c, t) in &self.columns {
            println!(
                "{}.{}: {} current, {} {verb}, {} changed, {} unreadable",
                c.table(),
                c.column(),
                t.current,
                t.rotated,
                t.changed,
                t.unreadable
            );
        }
        let t = self.recipients;
        println!(
            "jobs.payload.recipient: {} current, {} {verb}, {} changed, {} unreadable",
            t.current, t.rotated, t.changed, t.unreadable
        );
        let t = self.links;
        let verb = if check { "pending" } else { "re-derived" };
        println!(
            "queued mail links: {} {verb}, {} already current or gone",
            t.rotated, t.current
        );
    }
}

/// Rotates (or with `check`, only counts) every value sealed with `old`.
pub async fn run(pool: &PgPool, old: &MasterKey, new: &MasterKey, check: bool) -> Result<Report> {
    let mut report = Report::default();
    for column in SealedColumn::ALL {
        let tally = rotate_column(pool, column, old, new, check).await?;
        report.columns.push((column, tally));
    }
    report.recipients = rotate_recipients(pool, old, new, check).await?;
    report.links = rederive_links(pool, old, new, check).await?;
    if !check {
        let details = serde_json::json!({
            "rotated": report.rotated(),
            "unreadable": report.unreadable(),
        });
        ops::audit_rotation(pool, details)
            .await
            .ok()
            .context("could not record the rotation in the audit log")?;
    }
    Ok(report)
}

async fn rotate_column(
    pool: &PgPool,
    column: SealedColumn,
    old: &MasterKey,
    new: &MasterKey,
    check: bool,
) -> Result<Tally> {
    let (table, name) = (column.table(), column.column());
    let mut tally = Tally::default();
    let mut after = 0;
    loop {
        let rows = ops::sealed_batch(pool, column, after, BATCH)
            .await
            .with_context(|| format!("cannot read {table}.{name}"))?;
        let Some(last) = rows.last() else { break };
        after = last.id;
        for row in rows {
            if new.open_column(table, name, row.id, &row.value).is_ok() {
                tally.current += 1;
                continue;
            }
            let Ok(plain) = old.open_column(table, name, row.id, &row.value) else {
                tally.unreadable += 1;
                eprintln!("{table}.{name} id {}: opens with neither key", row.id);
                continue;
            };
            if check {
                tally.rotated += 1;
                continue;
            }
            let plain = SecretSlice::from(plain);
            let sealed = new
                .seal_column(table, name, row.id, plain.expose_secret())
                .ok()
                .context("sealing failed")?;
            if ops::replace_sealed(pool, column, row.id, &row.value, &sealed)
                .await
                .with_context(|| format!("cannot update {table}.{name}"))?
            {
                tally.rotated += 1;
            } else {
                tally.changed += 1;
            }
        }
    }
    Ok(tally)
}

async fn rotate_recipients(
    pool: &PgPool,
    old: &MasterKey,
    new: &MasterKey,
    check: bool,
) -> Result<Tally> {
    let mut tally = Tally::default();
    let mut after = 0;
    loop {
        let rows = ops::sealed_recipients(pool, after, BATCH)
            .await
            .context("cannot read mail jobs")?;
        let Some(last) = rows.last() else { break };
        after = last.id;
        for row in rows {
            if new.previous_address(row.id, &row.recipient).is_ok() {
                tally.current += 1;
                continue;
            }
            let Ok(address) = old.previous_address(row.id, &row.recipient) else {
                tally.unreadable += 1;
                eprintln!(
                    "jobs.payload.recipient id {}: opens with neither key",
                    row.id
                );
                continue;
            };
            if check {
                tally.rotated += 1;
                continue;
            }
            let sealed = new
                .seal_previous_address(row.id, address.expose_secret())
                .ok()
                .context("sealing failed")?;
            if ops::replace_recipient(pool, row.id, &row.recipient, &sealed)
                .await
                .context("cannot update a mail job")?
            {
                tally.rotated += 1;
            } else {
                tally.changed += 1;
            }
        }
    }
    Ok(tally)
}

/// Queued mails derive their link from the nonce with the key at send time; their stored
/// hash moves to the new derivation so the link still works once sent. Links already
/// sent keep their hash (only the hash is compared when they are used).
async fn rederive_links(
    pool: &PgPool,
    old: &MasterKey,
    new: &MasterKey,
    check: bool,
) -> Result<Tally> {
    let mut tally = Tally::default();
    let mut after = 0;
    loop {
        let rows = ops::pending_tokens(pool, after, BATCH)
            .await
            .context("cannot read mail jobs")?;
        let Some(last) = rows.last() else { break };
        after = last.job;
        for row in rows {
            if check {
                tally.rotated += 1;
                continue;
            }
            let derive = |key: &MasterKey| match row.purpose {
                TokenPurpose::Invitation => key.invite_token(&row.nonce),
                TokenPurpose::PasswordReset => key.reset_token(&row.nonce),
                TokenPurpose::EmailChange => key.email_token(&row.nonce),
            };
            let (Ok(before), Ok(after_token)) = (derive(old), derive(new)) else {
                bail!("key derivation failed");
            };
            let moved = ops::rederive_token(
                pool,
                row.purpose,
                row.target,
                &digest(before.expose_secret()),
                &digest(after_token.expose_secret()),
            )
            .await
            .context("cannot update a pending link")?;
            if moved {
                tally.rotated += 1;
            } else {
                tally.current += 1;
            }
        }
    }
    Ok(tally)
}

#[cfg(test)]
mod tests;

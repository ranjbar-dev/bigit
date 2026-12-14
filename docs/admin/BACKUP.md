# Backup and restore

This guide covers BiGit's own encrypted backups (`deploy/backup.sh`) and restores (`deploy/restore.sh`). In production, the host provider's snapshots and the dump that `release.sh` takes before every deployment remain the primary recovery path (DEPLOYMENT.md §8, DECISIONS.md "Operator decisions"). Use these scripts when you need:

- a portable, encrypted copy of one instance, for example before a risky change;
- a move to a new host;
- a restore drill.

The scripts run on the Docker host as root, from the deployed checkout (`/opt/bigit/deploy`). They drive the stack through `release.sh compose`, so they use the deployed images.

## What a backup contains

`deploy/backup.sh` writes `/var/backups/bigit/bigit-backup-<UTC time>/`. Change the location with `--output DIR` or `BIGIT_BACKUP_DIR`. The directory and its files are root-only (umask 077).

| File | Contents |
|---|---|
| `db.dump.age` | `pg_dump -Fc` of the `bigit` database: every table, including the audit log, sealed columns (still encrypted with the master key), token hashes and the job queue |
| `repos.tar.age` | The `repos` volume: every project, wiki and snippet repository |
| `storage.tar.age` | The `storage` volume: uploads, LFS objects, registry blobs, packages, CI artifacts and caches. `search/` is excluded because it is rebuilt from the database and the repositories |
| `secrets.tar.age` | Only with `--include-secrets`: `deploy/secrets/` without `backup_age_identity` |
| `SHA256SUMS` | Checksums of the archives |
| `MANIFEST` | Format, creation time, image and revision, PostgreSQL version, migration count and latest migration, consistency mode, recipient, components, and one line per archive with its SHA-256 and size |

Every archive is encrypted with [age](https://age-encryption.org) to the recipient in `secrets/backup_age_pubkey`, or to the file given with `--recipient-file`. Encryption runs in a throw-away container of the server image (`bigit-admin backup-encrypt`) with no network, no capabilities and a read-only root filesystem. The backup is never written to disk in plain text.

BiGit accepts only post-quantum hybrid age keys (`age1pq1…` recipients, `AGE-SECRET-KEY-PQ-1…` identities). `bigit admin init` creates such a pair. `bigit-admin backup-keygen --identity FILE --recipient FILE` creates another; it refuses to overwrite existing files and writes mode 0600. Keep the identity offline (DEPLOYMENT.md §5). Without it, a backup cannot be opened.

**Secrets are not in a default backup.** The master key, the registry signing key, the SSH host key and the database passwords are what make a backup usable, so keep them separately from the backups, as you keep the age identity. `--include-secrets` adds them, encrypted with the same age key. Then anyone holding the identity can open everything. Use it only when the identity is stored as carefully as the master key itself.

## Consistency

- **Default (maintenance).** The script stops `server` and `worker` (the web app answers with errors meanwhile), dumps the database, archives both volumes and starts the services again. A trap restarts them even if the backup fails. The backup is a consistent point in time. The downtime is the dump time plus the copy time, typically a few minutes for a small instance.
- **`--online`.** Nothing is stopped. The database is dumped first (a consistent snapshot), then the files are read. Files can therefore only be newer than the database. Orphaned objects are harmless: an unreferenced LFS object or blob is collected by GC. Two cases are not consistent:
  - a push that lands during the copy can leave that repository inconsistent in the archive;
  - an upload made after the dump has no database row.

  Use `--online` for frequent safety copies, and maintenance mode before upgrades and moves.

## Taking a backup

```bash
cd /opt/bigit/deploy
sudo ./backup.sh                          # maintenance mode, /var/backups/bigit
sudo ./backup.sh --online --keep 7        # no downtime; keep the newest 7 backups
```

`--keep N` deletes older `bigit-backup-*` directories in the output directory. It only deletes directories that contain a `MANIFEST`, and it never deletes the backup it has just written. The script prints the new directory on stdout and logs progress on stderr. It exits with status 0 on success, 1 on failure and 2 on a usage error. On failure, nothing is left under the final name; the work directory is `.bigit-backup-*.partial` and is removed.

To schedule backups, run the script from root's crontab or from a systemd timer, for example daily with `--online --keep 7` and weekly in maintenance mode. Copy the directories off the host if you want them to survive a host loss. They are encrypted, so any storage is acceptable.

## Restoring

`deploy/restore.sh` restores into an **empty** stack. That means a database volume that PostgreSQL has initialized but that holds no BiGit users, and empty `repos` and `storage` volumes. It never deletes a volume.

1. Prepare the target host as for a new installation (DEPLOYMENT.md §§1–5), with the **same secrets** as the source: the master key, `jwt_signing_key.pem`, `ssh_host_ed25519_key` and the mail files. Copy them from where you keep them, or extract them from `secrets.tar.age` (see below). Check out the same release as the backup, or a newer one.
2. Build the images without starting the stack: `sudo ./release.sh compose build`. Then initialize PostgreSQL: `sudo ./release.sh compose up -d postgres`.
3. Copy the backup directory to the host and the age identity to a root-only file (for example on a tmpfs). Run:

   ```bash
   sudo ./restore.sh --from /var/backups/bigit/bigit-backup-20261214T031500Z --identity /root/backup.key
   ```
4. Check the instance. Then delete the identity file from the host.

The script works in this order:

1. It verifies `MANIFEST`, the file names, the sizes and every SHA-256 checksum before it touches anything.
2. It refuses a non-empty target (exit 3) unless you pass `--force`. `--force` replaces the database and writes the files over the existing volumes. Use it only to retry a failed restore into the same fresh stack.
3. It decrypts every archive once and checks it: `pg_restore --list` for the dump and a tar listing for each volume archive. A wrong identity or a damaged archive stops here (exit 4) while nothing has been stopped or changed. Decryption runs in a throw-away container that reads the identity from stdin. The identity is never on a command line, in the environment or in a mount.
4. It stops `server`, `worker` and `web` and restores the dump with `pg_restore --single-transaction --exit-on-error` into a separate, new database `bigit_restore`. If that fails, `bigit_restore` is dropped and the existing `bigit` database is untouched (exit 4). Only after it succeeded is `bigit` renamed to `bigit_pre_restore` and `bigit_restore` renamed to `bigit`. PostgreSQL therefore needs free space for a second copy of the database during the restore. Then it extracts both volumes.
5. It runs the migrations. A backup from an older release is upgraded; a backup from a newer release is refused (exit 5).
6. It verifies the audit log's hash chain (exit 6 if it is broken), drops `bigit_pre_restore`, queues a full search reindex and starts the stack (`--no-start` leaves it stopped). If a step after the switch fails, `bigit_pre_restore` is kept and the error names it. A later restore refuses to start while it exists: inspect it, then drop it (`DROP DATABASE bigit_pre_restore`) or rename it back.

Exit status: 0 restored, 1 failed, 2 usage, 3 target not empty, 4 backup invalid, damaged or wrong identity, 5 migrations failed, 6 audit chain broken.

`secrets.tar.age` is never restored automatically, because a restore must not overwrite the target's secrets. To extract it, run:

```bash
{ cat /root/backup.key; echo; cat secrets.tar.age; } |
  sudo docker run --rm -i --network none --read-only --cap-drop ALL --user 10001:10001 \
    --entrypoint /usr/local/bin/bigit-admin bigit-server:<sha> backup-decrypt > secrets.tar
```

Then unpack `secrets.tar` into an empty `deploy/secrets/` with the owners and modes of DEPLOYMENT.md §5.

After a restore:

- Sessions in the backup are still valid. Revoke them from the admin area if the backup may have been exposed.
- Runners keep their tokens.
- Webhook deliveries and mail jobs that were queued resume. The worker sends mail only once outbound mail is enabled (DEPLOYMENT.md §5.1).

## Restore test

`deploy/backup-restore-test.sh` runs the whole cycle on two throw-away Compose projects built from the development Compose file. It uses its own image tags and host ports, and removes only its own projects. The steps are:

1. Seed project A through the API and Git: an administrator, a group, a project with a pushed repository and an LFS object, an issue with an upload, a wiki page, a generic package and a registry image.
2. Back up A twice (maintenance, then `--online --keep 1`) and check pruning.
3. Delete A with its volumes.
4. Check that a damaged backup is refused.
5. Restore into project B, and check that a second restore is refused without `--force`. Check that a forced restore with a wrong identity or a truncated dump (both refused before anything is touched) and one whose dump is well-formed but cannot be applied (restored into `bigit_restore`, which is then dropped) all exit 4 and leave B's database unchanged.
6. Verify every seeded object byte for byte, sign-in and search.

CI runs it in the `backup-restore` job of `.github/workflows/check.yml`. To run it locally:

```bash
BIGIT_TEST_PROJECT=bigit-restore-local deploy/backup-restore-test.sh
```

The test uses ports 23050 and 23080 by default (`BIGIT_TEST_PORT=23000`). `BIGIT_TEST_BUILD=0` reuses images it has already built. `BIGIT_TEST_KEEP=1` keeps both projects so you can inspect them.

## Audit log verification, export and pruning

The audit log is append-only and hash-chained (SECURITY.md §9). The worker verifies the whole chain at most once every 23 hours and records the result; `GET /api/v1/admin/health` reports it (`audit_chain.status` is `ok`, `broken` or `unknown` before the first run). To check it now, and record the result:

```bash
sudo deploy/release.sh compose exec -T server /usr/local/bin/bigit-admin audit-verify   # exit 6 when broken
```

Retention is forever by default. To keep the log short, export the old events first, keep the export with your backups, then prune them. Pruning needs the owner role, so it runs in the one-shot `migrate` container, which is the only one that receives the owner URL:

```bash
sudo deploy/release.sh compose exec -T server /usr/local/bin/bigit-admin audit-export --before 2026-01-01 \
  > /var/backups/bigit/audit-before-2026-01-01.jsonl
sudo deploy/release.sh compose run --rm --no-deps -T --entrypoint /usr/local/bin/bigit-admin migrate \
  audit-prune --before 2026-01-01
```

The export has one JSON object per line with every column (hashes in hex). `audit-prune` refuses to run on a broken chain. It deletes the events that occurred before the date (00:00 UTC) and writes an `audit.pruned` event recording how many were deleted and the hash the remaining chain starts from, so verification still passes afterwards, while a deletion without such a record is reported as a break.

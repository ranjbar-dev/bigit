# Upgrading and rolling back

Releases are commits. `deploy/release.sh` builds images tagged with the commit SHA on the server, takes a verified database dump, migrates and recreates the services. [DEPLOYMENT.md §9](../DEPLOYMENT.md#9-releases-and-rollback) describes each step of the script. This page is the operator's checklist.

## Before an upgrade

1. Read the commits between the deployed release (`sudo deploy/release.sh status`) and the target. Look especially at new files in `crates/bigit-db/migrations/`. A migration is the **point of no return**: once it has run, rolling back the images does not undo it.
2. Check the free disk space (`df -h /var/lib/docker /var/backups`). The build needs a few GB, and the dump needs roughly the database size.
3. If the release has migrations, take a full backup as well as the automatic dump. The dump covers only the database; `backup.sh` also covers repositories and storage, in maintenance mode, which makes it consistent:

   ```bash
   sudo /opt/bigit/deploy/backup.sh --keep 3
   ```
4. Make sure that a provider snapshot from the last hours exists.

## Upgrade

```bash
cd /opt/bigit
sudo git fetch origin
sudo git checkout --detach <sha>
sudo deploy/release.sh
```

The old containers keep serving until the new images are built and migrated. If the build or a migration fails, the script stops and the running services are unchanged. A failed migration leaves the steps committed before it in place; the dump printed in the error covers that case. After the script reports `deployed`, check:

- sign-in;
- a project page;
- a `git clone` over SSH and over HTTPS;
- a registry `docker login`.

If monitoring is enabled, watch the "BiGit overview" dashboard for errors (docs/admin/MONITORING.md).

## Rollback

```bash
sudo /opt/bigit/deploy/release.sh rollback
```

Rollback re-tags the previous release's images and recreates the services without running migrations. It always takes a fresh dump first.

- **No migrations in the release:** the rollback is complete.
- **Additive migrations** (new tables, new nullable columns, new indexes): the previous release usually runs on the newer schema. Check it the same way as after an upgrade.
- **The previous release cannot run on the newer schema:** restore the dump taken before the upgrade. Its path is the `BACKUP=` line of `deploy/.release` before the rollback and of `deploy/.release.previous` after it (`release.sh status` shows both). With `secrets/backup_age_pubkey` present it is encrypted (`.dump.age`), so you need the offline age identity. Follow DEPLOYMENT.md §8, which checks that the dump decrypts before anything is changed. Writes made after that dump are lost. To restore repositories and storage too, restore the full backup from step 3 into a fresh stack with `restore.sh` (docs/admin/BACKUP.md).

Do not redeploy an older commit with `release.sh` to go back. The older migrator refuses the newer schema, and the stack keeps running the current release.

## Housekeeping

- `release.sh` never removes images. Remove images older than the previous release with `docker image rm bigit-server:<sha> bigit-web:<sha> bigit-mail:<sha>`. It keeps the newest 10 pre-deploy dumps in `/var/backups/bigit` (`BIGIT_RELEASE_DUMPS_KEEP=N` changes the number) plus the ones named in `.release` and `.release.previous`, and deletes older ones after a successful deploy or rollback. Full backups (`bigit-backup-*` directories) are never touched by it; prune them with `backup.sh --keep N`.
- After an upgrade that changes `crates/bigit-runner`, update the runner (docs/admin/RUNNER.md §5).

# Rotating the master key

The 32-byte master key (`secrets/secret_key`, mounted as `BIGIT__SECRET_KEY_FILE`) seals secrets at rest. It uses XChaCha20-Poly1305 with associated data `table:column:id`, so a sealed value cannot be moved to another row or column. It also derives the tokens of the links in invitation, password-reset and email-confirmation mails (HMAC-SHA-256). `bigit-admin rotate-key` moves everything to a new key. Rotate it when the key may have been exposed, when someone who had access leaves, or on a schedule.

Other keys rotate on their own:

- Registry tokens: `BIGIT__REGISTRY__JWT_PREVIOUS_KEY_FILE`, see DEPLOYMENT.md §5.
- The SSH host key: replace the file, then clients see a changed host key.
- Backups: create a new age pair with `backup-keygen`.

## What rotation covers

| Data | Where | What `rotate-key` does |
|---|---|---|
| TOTP secrets | `users.totp_secret_enc` | Re-sealed under the new key |
| CI/CD variables (project, group, instance) | `ci_variables.value_enc` | Re-sealed |
| Pipeline schedule variables | `ci_schedule_variables.value_enc` | Re-sealed |
| Variables of manually run and triggered pipelines | `ci_pipelines.variables_enc` | Re-sealed |
| Queued pipeline requests | `ci_pipeline_requests.variables_enc` | Re-sealed |
| Webhook secret tokens | `webhooks.secret_enc` | Re-sealed |
| Mirror credentials | `mirrors.credentials_enc` | Re-sealed |
| Import credentials (deleted when an import ends) | `imports.credentials_enc` | Re-sealed |
| Previous address in queued "email changed" notices | `jobs.payload.recipient` (`send_email` jobs) | Re-sealed |
| Links in mails not yet sent (invitation, password reset, email confirmation) | `invitations`, `password_resets` and `email_changes` `.token_hash` of jobs that have not completed | Hash re-derived from the new key, so the link the worker sends after the rotation works |

A test (`every_encrypted_column_is_rotated`) fails if a `bytea` column ending in `_enc` is added to the schema without being added to the rotation registry. It also checks that the application role may read and update every column the command writes.

## What rotation invalidates

| Item | Effect | Action |
|---|---|---|
| Unsubscribe links in mails already sent (sealed, valid 60 days) | Stop working unless the old key stays configured as the previous key | Keep `BIGIT__SECRET_KEY_PREVIOUS_FILE` for 60 days if that matters |
| Git LFS transfer tokens (sealed, valid 30 minutes) | Running LFS transfers fail and clients request a new token | None. Rotate in maintenance mode |
| A value that neither key opens (already broken or tampered with) | Reported as unreadable and left unchanged; exit status 4 | Investigate; for a dead row, delete it or set the value again in the UI |

These are **not** affected:

- password hashes (Argon2id), and the hashes of personal access, runner, deploy and session tokens: they are hashes, not sealed values;
- links in mails that were already sent: the database keeps only their hash, so they keep working until they expire;
- outgoing webhook signatures (each hook's own secret signs them);
- registry tokens, the SSH host key, the database passwords and backups.

## How it works

Each run reads every sealed value in batches of 500 rows, in id order:

- a value that opens with the new key is skipped;
- a value that opens with the old key is re-sealed with the new key and written back with a compare-and-swap (`UPDATE … WHERE id = $1 AND col = <the value read>`);
- if the row changed in the meantime, the run skips it and the next run picks it up.

Each row is a separate transaction. A run can be interrupted at any time and repeated safely, and a value is never left half-written. Plaintext is held only in memory, in zeroizing buffers.

`--check` changes nothing. It counts the values still under the old key, the unreadable ones and the pending links. It exits with status 3 if anything is still under the old key, 4 if something is unreadable, and 0 otherwise. A real run writes an `admin.rotate_key` event (counts only) to the audit log.

The server and the worker hold a **key ring**. They seal with the current key (`BIGIT__SECRET_KEY_FILE`) and open with the current key, then with the optional previous key (`BIGIT__SECRET_KEY_PREVIOUS_FILE`). Configuring the same key twice is refused at start.

## Procedure (maintenance mode, recommended)

Run as root on the server, in `/opt/bigit/deploy`. The procedure stops the server and the worker for a few minutes. The worker must be stopped: otherwise it could send a queued mail with a link derived from the old key after the hash has moved to the new one.

```bash
cd /opt/bigit/deploy
admin() { sudo ./release.sh compose run --rm --no-deps -T --entrypoint /usr/local/bin/bigit-admin \
            -v "$PWD/secrets:/rotate" server "$@"; }

# 1. Generate the new key next to the old one (mode 0600, never printed).
admin generate-key --output /rotate/secret_key.new

# 2. Stop the application, then take a backup (docs/admin/BACKUP.md).
sudo ./release.sh compose stop server worker web
sudo ./backup.sh

# 3. Re-seal everything. Repeat until it reports 0 values left; it is safe to interrupt.
admin rotate-key --old /rotate/secret_key --new /rotate/secret_key.new

# 4. Swap the files: the new key becomes current.
sudo mv secrets/secret_key secrets/secret_key.previous
sudo mv secrets/secret_key.new secrets/secret_key

# 5. Start again and confirm that nothing is left under the old key (exit status 0).
sudo ./release.sh compose up -d --no-build
admin rotate-key --old /rotate/secret_key.previous --new /rotate/secret_key --check
```

Then do one of the following:

- **Retire the old key.** Delete `secrets/secret_key.previous` (overwrite it with `shred -u`), and remove it from every backup of the `secrets/` directory.
- **Keep the old key for 60 days.** Unsubscribe links in mails that were already sent keep working. Add this to `docker-compose.override.yml`, then run `release.sh compose up -d`:

  ```yaml
  services:
    server: &previous-key
      environment:
        BIGIT__SECRET_KEY_PREVIOUS_FILE: /run/secrets/bigit_secret_key_previous
      secrets:
        - {source: secret_key_previous, target: bigit_secret_key_previous}
    worker: *previous-key
  secrets:
    secret_key_previous: {file: ./secrets/secret_key.previous}
  ```

  After 60 days, remove the override entries, restart and delete the file.

If the old key was exposed, also rotate what it protected. An attacker who had the key and a copy of the database could read those values. That means CI/CD variables (tokens to other systems), webhook secrets, and mirror and import credentials. TOTP users should re-enroll if the database was exposed too.

## Online variant

To keep the web app and API available, configure the new key as the previous key first (override above, but pointing at `secret_key.new`), restart the server, and stop only the worker. Then run step 3. While the command runs, the server reads both keys but still seals new values with the old key. Swap the files as in step 4, point the override at `secret_key.previous`, restart the server and the worker, and run `rotate-key` a second time to pick up values written during the window. Finish with `--check`. LFS transfers in progress during the restart fail once and retry.

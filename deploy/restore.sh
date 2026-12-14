#!/usr/bin/env bash
# BiGit restore (ADM-5; docs/admin/BACKUP.md). Runs on the Docker host against the Compose stack.
#
#   deploy/restore.sh --from DIR --identity FILE [--force] [--no-start]
#
# Restores a backup written by deploy/backup.sh into an EMPTY stack: a fresh database
# volume (PostgreSQL initialized, no BiGit data) and empty repository and storage volumes.
# The secrets of the target (master key, registry and SSH keys) must be the ones the backup
# was taken with; they are not part of the backup unless --include-secrets was used.
#
#   1. checks MANIFEST and every SHA-256 checksum before touching anything;
#   2. refuses a target that holds data (users in the database or files in the volumes)
#      unless --force, which replaces the database and writes the files over the existing
#      ones (it never deletes volumes or files);
#   3. decrypts every archive once and checks it (pg_restore --list of the dump, a tar
#      listing of each volume archive), so a wrong identity or a damaged archive is
#      refused while the target is still untouched;
#   4. stops server and worker and restores the dump into a separate database
#      (bigit_restore). Only when pg_restore succeeded is the current database renamed to
#      bigit_pre_restore and bigit_restore renamed to bigit, so a failed restore leaves the
#      existing data in place. Then the repository and storage volumes are restored;
#   5. runs migrations (a backup from an older release is upgraded; one from a newer
#      release is refused by the migrator), verifies the audit hash chain, queues a full
#      search reindex and starts the stack (unless --no-start). bigit_pre_restore is
#      dropped only after all of this succeeded; on a later failure it is kept and named.
#
# Exit status: 0 restored, 1 failed, 2 usage, 3 target not empty, 4 backup invalid or
# damaged, 5 migrations failed (backup newer than this release), 6 audit chain broken.
set -Eeuo pipefail
umask 077

DEPLOY_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)
FROM=""
IDENTITY=""
FORCE=0
START=1

log() { printf '%s restore: %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$*" >&2; }
fail() { # status message
  log "ERROR: $2"
  exit "$1"
}
usage() {
  sed -n '2,4p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2
  exit 2
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --from) [[ $# -ge 2 ]] || usage; FROM=$2; shift 2 ;;
    --identity) [[ $# -ge 2 ]] || usage; IDENTITY=$2; shift 2 ;;
    --force) FORCE=1; shift ;;
    --no-start) START=0; shift ;;
    -h | --help) usage ;;
    *) usage ;;
  esac
done
[[ -n $FROM && -n $IDENTITY ]] || usage
[[ -r $IDENTITY ]] || fail 1 "cannot read the identity file $IDENTITY"

compose() {
  if [[ -n ${COMPOSE_FILE:-} ]]; then
    docker compose "$@"
  else
    "$DEPLOY_DIR/release.sh" compose "$@"
  fi
}

# The image of one service (`config --images SERVICE` also lists its dependencies). A
# service with only a build section gets Compose's default name, <project>-<service>.
service_image() {
  compose config "$1" | awk -v s="  $1:" '
    /^name: / {project = $2}
    $0 == s {c = 1; next}
    /^  [^ ]/ {c = 0}
    c && /^    image: / {image = $2}
    END {print (image != "" ? image : project "-" substr(s, 3, length(s) - 3))}'
}

# 1. Verify the backup.
MANIFEST="$FROM/MANIFEST"
[[ -f $MANIFEST ]] || fail 4 "$FROM has no MANIFEST"
manifest() { sed -n "s/^$1=//p" "$MANIFEST" | head -n 1; }
[[ $(manifest format) == bigit-backup/1 ]] || fail 4 "unknown backup format"
components=$(manifest components)
for c in db repos storage; do
  [[ " $components " == *" $c "* ]] || fail 4 "the backup lacks $c"
done
files=0
while read -r sum size file; do
  [[ $file =~ ^[a-z]+\.(dump|tar)\.age$ ]] || fail 4 "unexpected file name in MANIFEST: $file"
  [[ -f $FROM/$file ]] || fail 4 "$file is missing"
  [[ $(wc -c <"$FROM/$file" | tr -d ' ') == "$size" ]] || fail 4 "$file has the wrong size"
  [[ $(sha256sum <"$FROM/$file" | cut -d' ' -f1) == "$sum" ]] || fail 4 "$file fails its checksum"
  files=$((files + 1))
done < <(sed -n 's/^file=//p' "$MANIFEST")
[[ $files -ge 3 ]] || fail 4 "MANIFEST lists no files"
log "backup verified: $files files, created $(manifest created), $(manifest migrations) migrations, revision $(manifest bigit_revision)"

IMAGE=$(service_image server)
docker image inspect "$IMAGE" >/dev/null 2>&1 || fail 1 "image $IMAGE is missing (build or deploy first)"

# Decrypts FILE to stdout in a throw-away container. The identity goes first on stdin, so
# it never appears in a command line, the environment or a mount.
open_archive() {
  { cat "$IDENTITY" && echo && cat "$FROM/$1"; } |
    docker run --rm -i --network none --read-only --cap-drop ALL \
      --security-opt no-new-privileges --user 10001:10001 \
      --entrypoint /usr/local/bin/bigit-admin "$IMAGE" backup-decrypt
}
in_server() {
  compose run --rm --no-deps -T --entrypoint "$1" server "${@:2}"
}
psql_owner() {
  compose exec -T postgres psql -X -q -v ON_ERROR_STOP=1 -U bigit_owner -d bigit -At "$@"
}
psql_admin() {
  compose exec -T postgres psql -X -q -v ON_ERROR_STOP=1 -U bigit_owner -d postgres -At "$@"
}

# 2. Check that the target is empty.
log "starting postgres"
compose up -d postgres >/dev/null
deadline=$((SECONDS + 120))
until compose exec -T postgres pg_isready -h 127.0.0.1 -U bigit_owner -d bigit >/dev/null 2>&1; do
  ((SECONDS < deadline)) || fail 1 "postgres did not become ready"
  sleep 2
done
users=0
if [[ $(psql_owner -c "SELECT to_regclass('public.users') IS NOT NULL") == t ]]; then
  users=$(psql_owner -c "SELECT count(*) FROM users")
fi
found=$(in_server find /data/repos /data/storage -type f ! -path '/data/storage/search/*' | head -n 1 || true)
if [[ $users != 0 || -n $found ]]; then
  if [[ $FORCE -eq 0 ]]; then
    fail 3 "the target is not empty ($users users in the database${found:+, files in the volumes}); restore into a fresh stack or pass --force"
  fi
  log "--force: replacing the database and writing files over the existing volumes"
fi
[[ $(psql_admin -c "SELECT count(*) FROM pg_database WHERE datname = 'bigit_pre_restore'") == 0 ]] ||
  fail 1 "a database bigit_pre_restore is left from an earlier restore; check it and drop it (DROP DATABASE bigit_pre_restore) before restoring again; nothing was changed"

# 3. Decrypt and check every archive before anything is stopped or replaced. The age
# stream is authenticated, so a wrong identity or a modified archive fails here; the
# listing proves the plaintext is a dump or a tar archive. `cat` drains what the listing
# does not read, so the decryption always runs to its end (and its authentication check).
log "checking that every archive decrypts and is readable"
open_archive db.dump.age |
  compose exec -T postgres sh -c 'pg_restore --list >/dev/null && cat >/dev/null' ||
  fail 4 "db.dump.age cannot be decrypted or is not a database dump (wrong identity or damaged archive); nothing was changed"
for archive in repos.tar.age storage.tar.age; do
  open_archive "$archive" | in_server sh -c 'tar -tf - >/dev/null && cat >/dev/null' ||
    fail 4 "$archive cannot be decrypted or is not a tar archive (wrong identity or damaged archive); nothing was changed"
done

# 4. Restore.
mapfile -t running < <(compose ps --status running --services 2>/dev/null | grep -xE 'server|worker|web' || true)
if [[ ${#running[@]} -gt 0 ]]; then
  log "stopping ${running[*]}"
  compose stop "${running[@]}" >/dev/null
fi

log "restoring the database into bigit_restore"
# A pristine database (fresh from template1, as initdb made it); the dump recreates everything.
# A leftover from an earlier failed attempt is dropped first.
psql_admin -c "DROP DATABASE IF EXISTS bigit_restore WITH (FORCE)" \
  -c "CREATE DATABASE bigit_restore OWNER bigit_owner" >/dev/null ||
  fail 1 "cannot create the database bigit_restore; nothing was changed"
if ! open_archive db.dump.age |
  compose exec -T postgres pg_restore -U bigit_owner -d bigit_restore --exit-on-error --single-transaction --no-owner --role=bigit_owner; then
  psql_admin -c "DROP DATABASE IF EXISTS bigit_restore WITH (FORCE)" >/dev/null || true
  fail 4 "the database could not be restored (damaged archive or wrong identity); the existing database was not changed"
fi
log "switching to the restored database (the previous one is kept as bigit_pre_restore until the restore is complete)"
# Renaming needs a database nobody is connected to; health checks may connect at any time,
# so the session ends the others and renames right away, a few times if needed.
moved=0
for _ in 1 2 3 4 5; do
  if psql_admin -c "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = 'bigit' AND pid <> pg_backend_pid()" \
    -c "ALTER DATABASE bigit RENAME TO bigit_pre_restore" >/dev/null 2>&1; then
    moved=1
    break
  fi
  sleep 1
done
[[ $moved -eq 1 ]] || {
  psql_admin -c "DROP DATABASE IF EXISTS bigit_restore WITH (FORCE)" >/dev/null || true
  fail 1 "cannot rename the database bigit (still in use?); the existing database was not changed"
}
if ! psql_admin -c "ALTER DATABASE bigit_restore RENAME TO bigit" >/dev/null; then
  psql_admin -c "ALTER DATABASE bigit_pre_restore RENAME TO bigit" >/dev/null ||
    fail 1 "cannot switch databases: the previous database is bigit_pre_restore and the restored copy bigit_restore; rename one of them to bigit by hand"
  fail 1 "cannot switch to the restored database; the existing database was put back (the restored copy is bigit_restore)"
fi

log "restoring repositories"
open_archive repos.tar.age | in_server tar -C /data/repos -xf - ||
  fail 4 "the repositories could not be restored (the previous database is kept as bigit_pre_restore)"
log "restoring storage"
open_archive storage.tar.age | in_server tar -C /data/storage -xf - ||
  fail 4 "the storage volume could not be restored (the previous database is kept as bigit_pre_restore)"
if [[ " $components " == *" secrets "* ]]; then
  log "the backup contains secrets.tar.age; it is NOT restored automatically (docs/admin/BACKUP.md)"
fi

# 5. Upgrade, verify and start.
log "running migrations"
compose run --rm --no-deps migrate >/dev/null 2>&1 ||
  fail 5 "migrations failed: the backup may come from a newer release than this checkout (the previous database is kept as bigit_pre_restore)"

log "verifying the audit hash chain"
# The same check as the audit_chain_verify job (bigit-db audit_chain): every hash, every link,
# and the first event links to zeros or to the anchor of the newest prune (bigit-admin audit-prune).
broken=$(psql_owner -c "SET timezone = 'UTC'" -c "
  WITH e AS (
    SELECT id, prev_hash, row_hash, lag(row_hash) OVER (ORDER BY id) AS before,
           digest(prev_hash || convert_to((to_jsonb(a) - 'prev_hash' - 'row_hash')::text, 'UTF8'), 'sha256') AS computed
      FROM audit_events a)
  SELECT count(*) FROM e
   WHERE computed <> row_hash
      OR (before IS NOT NULL AND prev_hash <> before)
      OR (before IS NULL AND prev_hash <> decode(repeat('00', 32), 'hex')
          AND prev_hash IS DISTINCT FROM (
            SELECT decode(details->>'anchor', 'hex') FROM audit_events
             WHERE action = 'audit.pruned' AND details->>'anchor' ~ '^[0-9a-f]{64}\$'
             ORDER BY id DESC LIMIT 1))")
[[ $broken == 0 ]] || fail 6 "the audit hash chain has $broken broken links (the previous database is kept as bigit_pre_restore)"

log "dropping the previous database bigit_pre_restore"
psql_admin -c "DROP DATABASE IF EXISTS bigit_pre_restore WITH (FORCE)" >/dev/null ||
  log "could not drop bigit_pre_restore; drop it by hand once the instance is checked"

log "queueing a full search reindex"
in_server /usr/local/bin/bigit-admin search-reindex >/dev/null

if [[ $START -eq 1 ]]; then
  log "starting the stack"
  compose up -d --no-build >/dev/null
fi
log "restore complete. Check the instance, then remove the decrypted identity from this host."

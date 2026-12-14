#!/usr/bin/env bash
# BiGit backup (ADM-5; docs/admin/BACKUP.md). Runs on the Docker host against the Compose stack.
#
#   deploy/backup.sh [--output DIR] [--online] [--include-secrets] [--keep N] [--recipient-file FILE]
#
# Writes DIR/bigit-backup-<UTC time>/ (default DIR: /var/backups/bigit) containing
#   db.dump.age        pg_dump -Fc of the database
#   repos.tar.age      every Git repository (projects, wikis, snippets)
#   storage.tar.age    the storage volume (uploads, LFS, registry, packages, artifacts, CI
#                      caches) without search/ (rebuilt from the database and repositories)
#   secrets.tar.age    only with --include-secrets: deploy/secrets/ without backup_age_identity
#   MANIFEST, SHA256SUMS
# Every archive is encrypted with age to secrets/backup_age_pubkey (or --recipient-file);
# the matching identity is needed to restore and is never stored on the server.
#
# Consistency: by default the server and worker are stopped while the database is dumped and
# the volumes are read (a few minutes of maintenance), then started again. With --online they
# keep running: the dump is taken first, then the files, so the files can only be newer than
# the database (restore tolerates objects the database does not know), but a push during the
# copy can leave a repository inconsistent in the backup.
#
# The Compose stack is the production one (deploy/release.sh compose). When COMPOSE_FILE is
# set, plain `docker compose` is used instead with COMPOSE_FILE/COMPOSE_PROJECT_NAME (tests).
#
# Exit status: 0 done, 1 failed (nothing partial is left under the final name), 2 usage.
set -Eeuo pipefail
umask 077

DEPLOY_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)
OUTPUT=${BIGIT_BACKUP_DIR:-/var/backups/bigit}
ONLINE=0
SECRETS=0
KEEP=0
RECIPIENT_FILE="$DEPLOY_DIR/secrets/backup_age_pubkey"

log() { printf '%s backup: %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$*" >&2; }
die() {
  log "ERROR: $*"
  exit 1
}
usage() {
  sed -n '2,4p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2
  exit 2
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --output) [[ $# -ge 2 ]] || usage; OUTPUT=$2; shift 2 ;;
    --online) ONLINE=1; shift ;;
    --include-secrets) SECRETS=1; shift ;;
    --keep) [[ $# -ge 2 && $2 =~ ^[1-9][0-9]*$ ]] || usage; KEEP=$2; shift 2 ;;
    --recipient-file) [[ $# -ge 2 ]] || usage; RECIPIENT_FILE=$2; shift 2 ;;
    -h | --help) usage ;;
    *) usage ;;
  esac
done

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

[[ -s $RECIPIENT_FILE ]] || die "no age recipient: $RECIPIENT_FILE (created by 'bigit admin init'; see docs/admin/BACKUP.md)"
RECIPIENT=$(tr -d '[:space:]' <"$RECIPIENT_FILE")
[[ $RECIPIENT =~ ^age1[0-9a-z]+$ ]] || die "$RECIPIENT_FILE does not hold an age recipient"
if [[ $SECRETS -eq 1 ]]; then
  [[ -d $DEPLOY_DIR/secrets ]] || die "--include-secrets: $DEPLOY_DIR/secrets does not exist"
fi

IMAGE=$(service_image server)
[[ -n $IMAGE ]] || die "cannot determine the server image"
docker image inspect "$IMAGE" >/dev/null 2>&1 || die "image $IMAGE is missing (build or deploy first)"
[[ -n $(compose ps -q postgres) ]] || die "postgres is not running"

# Encrypts stdin to the recipient in a throw-away container without network or privileges.
seal() {
  docker run --rm -i --network none --read-only --cap-drop ALL \
    --security-opt no-new-privileges --user 10001:10001 \
    --entrypoint /usr/local/bin/bigit-admin "$IMAGE" backup-encrypt --recipient "$RECIPIENT"
}
# Runs a command in a one-off server container (its volumes, user 10001, read-only root).
in_server() {
  compose run --rm --no-deps -T --entrypoint "$1" server "${@:2}"
}
psql_owner() {
  compose exec -T postgres psql -X -q -v ON_ERROR_STOP=1 -U bigit_owner -d bigit -At -c "$1"
}

STAMP=$(date -u +%Y%m%dT%H%M%SZ)
NAME="bigit-backup-$STAMP"
mkdir -p "$OUTPUT"
chmod 0700 "$OUTPUT"
WORK="$OUTPUT/.$NAME.partial"
mkdir "$WORK" || die "cannot create $WORK"

stopped=()
cleanup() {
  local status=$?
  if [[ ${#stopped[@]} -gt 0 ]]; then
    log "starting ${stopped[*]} again"
    compose start "${stopped[@]}" >/dev/null 2>&1 || log "could not start ${stopped[*]}; start them by hand"
  fi
  if [[ -d $WORK ]]; then
    rm -rf -- "$WORK"
  fi
  exit "$status"
}
trap cleanup EXIT

if [[ $ONLINE -eq 0 ]]; then
  mapfile -t running < <(compose ps --status running --services 2>/dev/null | grep -xE 'server|worker' || true)
  if [[ ${#running[@]} -gt 0 ]]; then
    log "maintenance: stopping ${running[*]}"
    compose stop "${running[@]}" >/dev/null
    stopped=("${running[@]}")
  fi
fi

log "collecting versions"
PG_VERSION=$(psql_owner "SHOW server_version") || die "cannot query postgres"
MIGRATIONS=$(psql_owner "SELECT count(*) FROM _sqlx_migrations WHERE success") || die "the database has no BiGit schema"
LATEST=$(psql_owner "SELECT coalesce(max(version),0) FROM _sqlx_migrations WHERE success")
REVISION=$(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$IMAGE" 2>/dev/null || true)

log "dumping the database"
compose exec -T postgres pg_dump -U bigit_owner -d bigit -Fc | seal >"$WORK/db.dump.age" ||
  die "pg_dump or encryption failed"

log "archiving repositories"
in_server tar -C /data/repos -cf - . | seal >"$WORK/repos.tar.age" ||
  die "archiving repositories failed"

log "archiving storage (without search/)"
in_server tar -C /data/storage --exclude ./search -cf - . | seal >"$WORK/storage.tar.age" ||
  die "archiving storage failed"

components="db repos storage"
if [[ $SECRETS -eq 1 ]]; then
  log "archiving deploy/secrets (encrypted; without backup_age_identity)"
  tar -C "$DEPLOY_DIR" --exclude secrets/backup_age_identity -cf - secrets | seal >"$WORK/secrets.tar.age" ||
    die "archiving secrets failed (run as root)"
  components+=" secrets"
fi

if [[ ${#stopped[@]} -gt 0 ]]; then
  log "maintenance over: starting ${stopped[*]}"
  compose start "${stopped[@]}" >/dev/null || log "could not start ${stopped[*]}; start them by hand"
  stopped=()
fi

(cd "$WORK" && sha256sum -- *.age >SHA256SUMS)
{
  printf 'format=bigit-backup/1\n'
  printf 'created=%s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  printf 'bigit_revision=%s\n' "${REVISION:-unknown}"
  printf 'image=%s\n' "$IMAGE"
  printf 'postgres_version=%s\n' "$PG_VERSION"
  printf 'migrations=%s\n' "$MIGRATIONS"
  printf 'latest_migration=%s\n' "$LATEST"
  printf 'consistency=%s\n' "$([[ $ONLINE -eq 1 ]] && echo online || echo maintenance)"
  printf 'encryption=age\n'
  printf 'recipient=%s\n' "$RECIPIENT"
  printf 'components=%s\n' "$components"
  printf 'excluded=storage/search\n'
  while read -r sum file; do
    file=${file#\*} # sha256sum marks binary mode with '*' on some platforms
    printf 'file=%s %s %s\n' "$sum" "$(wc -c <"$WORK/$file" | tr -d ' ')" "$file"
  done <"$WORK/SHA256SUMS"
} >"$WORK/MANIFEST"

mv "$WORK" "$OUTPUT/$NAME"
log "backup complete: $OUTPUT/$NAME ($(du -sh "$OUTPUT/$NAME" | cut -f1))"

if [[ $KEEP -gt 0 ]]; then
  mapfile -t old < <(find "$OUTPUT" -mindepth 1 -maxdepth 1 -type d -name 'bigit-backup-*' \
    -exec test -f '{}/MANIFEST' ';' -print | sort -r | tail -n +"$((KEEP + 1))")
  for dir in "${old[@]}"; do
    log "removing old backup $dir"
    rm -rf -- "$dir"
  done
fi
printf '%s\n' "$OUTPUT/$NAME"

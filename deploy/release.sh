#!/usr/bin/env bash
# BiGit release tool. Runs on the server from a clean git checkout of the commit to deploy.
#
#   deploy/release.sh [deploy]   build images tagged with the commit SHA, back up, migrate, recreate
#   deploy/release.sh rollback   return to the previously deployed images (migrations are not reversed)
#   deploy/release.sh status     show the deployed and previous versions
#   deploy/release.sh compose …  run docker compose with the deployed BIGIT_VERSION
#
# Never runs "down", never removes volumes or images, never writes to secrets/.
set -Eeuo pipefail
umask 077

DEPLOY_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)
STATE="$DEPLOY_DIR/.release"
PREVIOUS="$DEPLOY_DIR/.release.previous"
LOCK="$DEPLOY_DIR/.release.lock"
BACKUP_DIR=${BIGIT_BACKUP_DIR:-/var/backups/bigit}
# Pre-deploy dumps are encrypted to this age recipient when it exists (as deploy/backup.sh does).
RECIPIENT_FILE="$DEPLOY_DIR/secrets/backup_age_pubkey"
# Pre-deploy dumps kept (newest first); the dumps named in .release and .release.previous are
# always kept as well.
DUMPS_KEEP=${BIGIT_RELEASE_DUMPS_KEEP:-10}
HEALTH_TIMEOUT=${BIGIT_HEALTH_TIMEOUT:-300}
export BIGIT_SOURCE=${BIGIT_SOURCE:-https://github.com/ranjbar-dev/bigit}
# image repository -> the service whose running container identifies the deployed image
IMAGE_SERVICES=("bigit-server:server" "bigit-web:web" "bigit-mail:mail")

log() { printf '%s release: %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$*" >&2; }
die() {
  log "ERROR: $*"
  exit 1
}

compose() {
  local args=(--project-directory "$DEPLOY_DIR" -f "$DEPLOY_DIR/docker-compose.yml")
  if [[ -f "$DEPLOY_DIR/docker-compose.override.yml" ]]; then
    args+=(-f "$DEPLOY_DIR/docker-compose.override.yml")
  fi
  if [[ -f "$DEPLOY_DIR/.env" ]]; then
    args+=(--env-file "$DEPLOY_DIR/.env")
  fi
  docker compose "${args[@]}" "$@"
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

state_get() { # file key
  [[ -f "$1" ]] || return 0
  sed -n "s/^$2=//p" "$1" | tail -n 1
}

acquire_lock() {
  mkdir "$LOCK" 2>/dev/null || die "another release is running (remove $LOCK if it is stale)"
  trap 'rmdir "$LOCK" 2>/dev/null || true' EXIT
}

require_root() {
  [[ ${EUID} -eq 0 ]] || die "run as root: the database dump goes to a root-only directory"
}

running_image() { # service -> image ID of its running container, or nothing
  local id
  id=$(compose ps -q "$1" 2>/dev/null | head -n 1)
  [[ -n "$id" ]] && docker inspect --format '{{.Image}}' "$id"
  return 0
}

check_secrets() {
  local file missing=0
  while IFS= read -r file; do
    if [[ ! -s "$file" ]]; then
      log "missing secret file: $file"
      missing=1
    fi
  done < <(compose config | awk '/^secrets:/ {s = 1; next} /^[^ ]/ {s = 0} s && $1 == "file:" {print $2}')
  [[ $missing -eq 0 ]] || die "create secrets with the setup profile (docs/DEPLOYMENT.md §5)"
}

# Validate every Caddyfile with the same bind mounts and the same user (10001) the caddy
# service uses, so a file Caddy cannot read fails here rather than at start.
validate_caddy() {
  local image binds=() line type="" src="" dst="" candidates=() effective="" c
  image=$(service_image caddy)
  while IFS= read -r line; do
    case "$line" in
      "- type: "*) type=${line#- type: } src="" dst="" ;;
      "source: "*) src=${line#source: } ;;
      "target: "*)
        dst=${line#target: }
        if [[ $type == bind ]]; then
          if [[ $dst == /etc/caddy/Caddyfile ]]; then
            effective=$src
          else
            binds+=(-v "$src:$dst:ro")
          fi
        fi
        ;;
    esac
  done < <(compose config caddy | awk '/^  caddy:/ {c = 1; next} /^  [^ ]/ {c = 0} c' |
    awk '/^    volumes:/ {v = 1; next} /^    [^ -]/ {v = 0} v {sub(/^ +/, ""); print}')
  [[ -n $effective ]] || die "caddy has no /etc/caddy/Caddyfile bind mount"
  candidates=("$effective")
  for c in "$DEPLOY_DIR/Caddyfile" "$DEPLOY_DIR/Caddyfile.private"; do
    if [[ -f $c && $(cd "$(dirname "$c")" && pwd -P)/$(basename "$c") != "$effective" ]]; then
      candidates+=("$c")
    fi
  done
  for c in "${candidates[@]}"; do
    log "validating $c"
    docker run --rm --network none --user 10001:10001 "${binds[@]}" -v "$c:/etc/caddy/Caddyfile:ro" "$image" \
      caddy validate --adapter caddyfile --config /etc/caddy/Caddyfile >/dev/null 2>&1 ||
      die "Caddy rejected $c, or UID 10001 cannot read it or a file it imports (make them mode 0644; run: docker run --rm --user 10001:10001 -v $c:/etc/caddy/Caddyfile:ro $image caddy validate --config /etc/caddy/Caddyfile)"
  done
}

# Recreate caddy only if a bind-mounted file differs from what the running container sees
# (a git checkout replaces files, which leaves single-file bind mounts pointing at old content).
refresh_caddy() {
  local id line type="" src="" dst="" stale=0
  id=$(compose ps -q caddy | head -n 1)
  [[ -n $id ]] || return 0
  while IFS= read -r line; do
    case "$line" in
      "- type: "*) type=${line#- type: } ;;
      "source: "*) src=${line#source: } ;;
      "target: "*)
        dst=${line#target: }
        if [[ $type == bind && -f $src ]] &&
          [[ $(sha256sum <"$src" | cut -d' ' -f1) != $(docker exec "$id" sha256sum "$dst" 2>/dev/null | cut -d' ' -f1) ]]; then
          stale=1
        fi
        ;;
    esac
  done < <(compose config caddy | awk '/^  caddy:/ {c = 1; next} /^  [^ ]/ {c = 0} c' |
    awk '/^    volumes:/ {v = 1; next} /^    [^ -]/ {v = 0} v {sub(/^ +/, ""); print}')
  if [[ $stale -eq 1 ]]; then
    log "Caddy configuration changed; recreating caddy"
    compose up -d --no-build --no-deps --force-recreate caddy
  fi
}

wait_postgres() {
  local deadline=$((SECONDS + 120))
  until compose exec -T postgres pg_isready -h 127.0.0.1 -U bigit_owner -d bigit >/dev/null 2>&1; do
    ((SECONDS < deadline)) || die "postgres did not become ready"
    sleep 2
  done
}

# Encrypts stdin to the age recipient with bigit-admin from the server image, in a throw-away
# container without network or privileges (no age binary is needed on the host).
seal() { # recipient
  docker run --rm -i --network none --read-only --cap-drop ALL \
    --security-opt no-new-privileges --user 10001:10001 \
    --entrypoint /usr/local/bin/bigit-admin "$(service_image server)" backup-encrypt --recipient "$1"
}

# Runs in a command substitution (a subshell): its EXIT trap only removes its partial files.
backup_database() { # label -> path of a verified (and, with a recipient, encrypted) dump
  local stamp plain sealed recipient="" listing
  install -d -m 0700 -o root -g root "$BACKUP_DIR"
  if [[ -s $RECIPIENT_FILE ]]; then
    recipient=$(tr -d '[:space:]' <"$RECIPIENT_FILE")
    [[ $recipient =~ ^age1[0-9a-z]+$ ]] || die "$RECIPIENT_FILE does not hold an age recipient; nothing was changed"
  fi
  stamp=$(date -u +%Y%m%dT%H%M%SZ)
  plain="$BACKUP_DIR/bigit-$stamp-$1.dump"
  sealed="$plain.age"
  log "dumping database to ${recipient:+$sealed}${recipient:-$plain}"
  # The plaintext exists only while it is verified and encrypted, in the root-only directory.
  trap 'rm -f -- "$plain.partial" "$sealed.partial"' EXIT
  compose exec -T postgres pg_dump -U bigit_owner -d bigit -Fc >"$plain.partial" ||
    die "pg_dump failed; nothing was changed"
  listing=$(compose exec -T postgres pg_restore --list <"$plain.partial") ||
    die "pg_restore --list could not read $plain.partial; nothing was changed"
  [[ $listing == *"Format: CUSTOM"* ]] || die "$plain.partial is not a custom-format dump"
  chmod 0600 "$plain.partial"
  if [[ -n $recipient ]]; then
    seal "$recipient" <"$plain.partial" >"$sealed.partial" ||
      die "encrypting the dump failed; nothing was changed"
    [[ -s $sealed.partial ]] || die "the encrypted dump is empty; nothing was changed"
    chmod 0600 "$sealed.partial"
    rm -f -- "$plain.partial"
    mv "$sealed.partial" "$sealed"
    printf '%s\n' "$sealed"
  else
    log "WARNING: $RECIPIENT_FILE is missing; the dump is NOT encrypted (docs/admin/BACKUP.md)"
    mv "$plain.partial" "$plain"
    printf '%s\n' "$plain"
  fi
  trap - EXIT
}

# Keeps the newest DUMPS_KEEP pre-deploy dumps plus every dump named in the release state.
prune_dumps() {
  local keep=() dump name old=() k
  [[ $DUMPS_KEEP =~ ^[1-9][0-9]*$ ]] || die "BIGIT_RELEASE_DUMPS_KEEP must be a positive number"
  keep+=("$(state_get "$STATE" BACKUP)" "$(state_get "$PREVIOUS" BACKUP)")
  mapfile -t old < <(find "$BACKUP_DIR" -mindepth 1 -maxdepth 1 -type f \
    \( -name 'bigit-[0-9]*Z-*.dump' -o -name 'bigit-[0-9]*Z-*.dump.age' \) | sort -r | tail -n +"$((DUMPS_KEEP + 1))")
  for dump in "${old[@]}"; do
    name=$dump
    for k in "${keep[@]}"; do
      [[ -n $k && $k == "$dump" ]] && name=""
    done
    if [[ -n $name ]]; then
      log "removing old pre-deploy dump $dump"
      rm -f -- "$dump"
    fi
  done
}

wait_healthy() {
  local deadline=$((SECONDS + HEALTH_TIMEOUT)) bad svc state health restarts before
  log "waiting up to ${HEALTH_TIMEOUT}s for services to become healthy"
  while :; do
    bad=""
    for svc in postgres server web caddy mail; do
      [[ -n $(compose ps -q "$svc") ]] || bad+=" $svc(not running)"
    done
    while read -r svc state health; do
      [[ $state == running ]] || bad+=" $svc($state)"
      [[ -z $health || $health == healthy ]] || bad+=" $svc($health)"
    done < <(compose ps --format '{{.Service}} {{.State}} {{.Health}}' | grep -v '^migrate ' || true)
    if [[ -z $bad ]] &&
      compose exec -T caddy wget -q -O /dev/null http://server:8080/-/health 2>/dev/null &&
      compose exec -T caddy wget -q -O /dev/null http://web:3000/login 2>/dev/null; then
      break
    fi
    ((SECONDS < deadline)) || die "services not healthy:${bad:- HTTP probe failed}. Inspect with: $0 compose ps; $0 compose logs"
    sleep 3
  done
  # Catch crash loops: restart counts must be stable for 15 seconds.
  before=$(compose ps -q | xargs docker inspect --format '{{.Name}} {{.RestartCount}}' | sort)
  sleep 15
  restarts=$(compose ps -q | xargs docker inspect --format '{{.Name}} {{.RestartCount}}' | sort)
  [[ $before == "$restarts" ]] || die "a service is restarting: $(diff <(echo "$before") <(echo "$restarts") | grep '^>' | tr '\n' ' ')"
  log "all services healthy"
}

long_running_services() {
  compose config --services | grep -vx migrate
}

write_state() { # file version backup
  {
    printf 'BIGIT_VERSION=%s\n' "$2"
    printf 'DEPLOYED_AT=%s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    printf 'BACKUP=%s\n' "$3"
  } >"$1.tmp"
  chmod 0644 "$1.tmp"
  mv "$1.tmp" "$1"
}

cmd_deploy() {
  require_root
  acquire_lock
  local repo version current backup entry repo_name svc id previous
  repo=$(git -C "$DEPLOY_DIR" rev-parse --show-toplevel)
  [[ -z $(git -C "$repo" status --porcelain --untracked-files=all) ]] ||
    die "the checkout has uncommitted or untracked files; deploy only an exact commit"
  version=$(git -C "$repo" rev-parse --verify 'HEAD^{commit}')
  [[ $version =~ ^[0-9a-f]{40}$ ]] || die "cannot determine the commit SHA"
  export BIGIT_VERSION=$version
  BIGIT_BUILD_DATE=$(TZ=UTC0 git -C "$repo" show -s --date=iso-strict-local --format=%cd HEAD)
  export BIGIT_BUILD_DATE
  log "releasing $version"

  # 1. Validate everything before touching the running stack.
  compose config --quiet || die "docker compose config failed"
  check_secrets
  validate_caddy

  # 2. Build commit-tagged images while the old containers keep serving.
  # One service per image, one at a time: several services share bigit-server, and with the
  # containerd image store parallel builds of one tag can fail with "already exists".
  for entry in "${IMAGE_SERVICES[@]}"; do
    compose build "${entry#*:}" || die "image build failed; nothing was changed"
  done
  for entry in "${IMAGE_SERVICES[@]}"; do
    repo_name=${entry%%:*}
    [[ $(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.revision"}}' \
      "$repo_name:$version") == "$version" ]] || die "$repo_name:$version lacks the revision label"
  done

  # 3. Note the running images for rollback (unless this commit is already deployed).
  current=$(state_get "$STATE" BIGIT_VERSION)
  if [[ -z $current && -n $(compose ps -q) ]]; then
    current=legacy
  fi
  previous=""
  if [[ -n $current && $current != "$version" ]]; then
    previous="BIGIT_VERSION=$current"
    previous+=$'\n'"BACKUP=$(state_get "$STATE" BACKUP)"
    for entry in "${IMAGE_SERVICES[@]}"; do
      repo_name=${entry%%:*} svc=${entry#*:}
      id=$(running_image "$svc")
      previous+=$'\n'"IMAGE_${repo_name//-/_}=$id"
    done
  fi

  # 4. Back up the database before migrating.
  compose up -d --no-build --no-deps postgres
  wait_postgres
  backup=$(backup_database "pre-${version:0:12}")

  # 5. Migrate with the new image. On failure the old containers keep running.
  log "running migrations"
  if ! compose run --rm --no-deps migrate; then
    die "migration failed; the running services were not changed. Database dump: $backup"
  fi
  if [[ -n $previous ]]; then
    printf '%s\n' "$previous" >"$PREVIOUS.tmp"
    chmod 0644 "$PREVIOUS.tmp"
    mv "$PREVIOUS.tmp" "$PREVIOUS"
    log "recorded previous release $current for rollback"
  fi

  # 6. Recreate changed services and verify.
  compose up -d --no-build
  refresh_caddy
  wait_healthy
  write_state "$STATE" "$version" "$backup"
  prune_dumps
  log "deployed $version (rollback: $0 rollback)"
}

cmd_rollback() {
  require_root
  acquire_lock
  [[ -f $PREVIOUS ]] || die "no previous release recorded"
  local target current backup entry repo_name id tag
  target=$(state_get "$PREVIOUS" BIGIT_VERSION)
  current=$(state_get "$STATE" BIGIT_VERSION)
  [[ -n $target && -n $current ]] || die "release state is incomplete"
  log "rolling back from $current to $target (database migrations are not reversed)"
  for entry in "${IMAGE_SERVICES[@]}"; do
    repo_name=${entry%%:*}
    tag="$repo_name:$target"
    id=$(state_get "$PREVIOUS" "IMAGE_${repo_name//-/_}")
    if [[ -n $id ]]; then
      docker image inspect "$id" >/dev/null 2>&1 || die "previous image $id for $repo_name is gone"
      docker tag "$id" "$tag"
    elif ! docker image inspect "$tag" >/dev/null 2>&1; then
      log "$repo_name did not run in $target; keeping the current image"
      docker tag "$repo_name:$current" "$tag"
    fi
  done
  export BIGIT_VERSION=$target
  compose config --quiet || die "docker compose config failed"
  check_secrets
  validate_caddy
  wait_postgres
  backup=$(backup_database "rollback-${target:0:12}")
  # --no-deps skips the migrate service: older migrators refuse a schema with newer migrations.
  mapfile -t services < <(long_running_services)
  compose up -d --no-build --no-deps "${services[@]}"
  refresh_caddy
  wait_healthy
  # Swap state so that a second rollback returns to the newer release.
  {
    printf 'BIGIT_VERSION=%s\n' "$current"
    printf 'BACKUP=%s\n' "$(state_get "$STATE" BACKUP)"
    for entry in "${IMAGE_SERVICES[@]}"; do
      repo_name=${entry%%:*}
      printf 'IMAGE_%s=%s\n' "${repo_name//-/_}" \
        "$(docker image inspect --format '{{.Id}}' "$repo_name:$current" 2>/dev/null || true)"
    done
  } >"$PREVIOUS.tmp"
  chmod 0644 "$PREVIOUS.tmp"
  mv "$PREVIOUS.tmp" "$PREVIOUS"
  write_state "$STATE" "$target" "$backup"
  prune_dumps
  log "rolled back to $target. Schema changes from $current remain; restore the dump only if $target cannot run on it."
}

cmd_status() {
  printf 'deployed: %s\n' "$(state_get "$STATE" BIGIT_VERSION)"
  printf 'deployed at: %s\n' "$(state_get "$STATE" DEPLOYED_AT)"
  printf 'pre-deploy dump: %s\n' "$(state_get "$STATE" BACKUP)"
  printf 'previous pre-deploy dump: %s\n' "$(state_get "$PREVIOUS" BACKUP)"
  printf 'previous: %s\n' "$(state_get "$PREVIOUS" BIGIT_VERSION)"
  BIGIT_VERSION=$(state_get "$STATE" BIGIT_VERSION) compose ps
}

case "${1:-deploy}" in
  deploy) cmd_deploy ;;
  rollback) cmd_rollback ;;
  status) cmd_status ;;
  compose)
    shift
    BIGIT_VERSION=$(state_get "$STATE" BIGIT_VERSION)
    [[ -n $BIGIT_VERSION ]] || die "nothing deployed yet"
    export BIGIT_VERSION
    compose "$@"
    ;;
  *) die "usage: $0 [deploy|rollback|status|compose ARGS...]" ;;
esac

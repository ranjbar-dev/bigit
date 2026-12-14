#!/usr/bin/env bash
# Seeds a throw-away stack for the load test (docs/admin/LOADTEST.md) and writes
# OUT/config.json for the k6 scenarios. Never run it against a production instance.
#
#   deploy/loadtest/seed.sh BASE_URL OUT_DIR
#
# BASE_URL is the server's API origin as reachable from this host (it must equal the
# stack's BIGIT__EXTERNAL_URL, which is the expected Origin). The administrator is created
# with `bigit-admin create-admin` in the `server` service of the Compose project selected by
# COMPOSE_FILE/COMPOSE_PROJECT_NAME. Creates the group `load` with PROJECTS projects
# (default 5), each with a repository of ~40 files, ISSUES issues (default 30) with
# comments and MERGE_REQUESTS merge requests (default 5), plus the project `load/ci` with a
# .bigit-ci.yml for the optional pipeline scenario.
set -Eeuo pipefail
umask 077
[[ $# -eq 2 ]] || {
  sed -n '5p' "${BASH_SOURCE[0]}" | sed 's/^# //' >&2
  exit 2
}
BASE=${1%/}
OUT=$2
PROJECTS=${PROJECTS:-5}
ISSUES=${ISSUES:-30}
MERGE_REQUESTS=${MERGE_REQUESTS:-5}
PY=${PYTHON:-python3}
mkdir -p "$OUT"
OUT=${OUT%/}

json() { "$PY" -I -c 'import json,sys; v=json.load(sys.stdin); sys.stdout.write(str(eval(sys.argv[1])))' "$1"; }
cookie() { sed -n "s/^[Ss]et-[Cc]ookie: $1=\([^;]*\).*/\1/p" "$2" | tr -d '\r' | tail -n 1; }

USERNAME="load-admin"
PASSWORD=$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')
link=$(docker compose exec -T server /usr/local/bin/bigit-admin create-admin --username "$USERNAME" --email "$USERNAME@example.test")
invite=${link##*/invite/}
invite=${invite%%[[:space:]]*}
curl -fsS -D "$OUT/accept.h" -X POST -H "Origin: $BASE" -H 'Content-Type: application/json' \
  --data-binary "{\"password\":\"$PASSWORD\"}" "$BASE/api/v1/auth/invitations/$invite/accept" >/dev/null
SESSION=$(cookie __Host-bigit_session "$OUT/accept.h")
CSRF=$(cookie __Host-bigit_csrf "$OUT/accept.h")
rm -f "$OUT/accept.h"
session() {
  curl -fsS -X "$1" -H "Origin: $BASE" -H "Cookie: __Host-bigit_session=$SESSION; __Host-bigit_csrf=$CSRF" \
    -H "X-CSRF-Token: $CSRF" -H 'Content-Type: application/json' --data-binary "$3" "$BASE/api/v1$2"
}
expires=$(date -u -d '+7 days' +%Y-%m-%dT%H:%M:%SZ)
body="{\"name\":\"load\",\"scopes\":[\"api\",\"read_repository\",\"write_repository\"],\"expires_at\":\"$expires\"}"
if ! TOKEN=$(session POST /user/tokens "$body" 2>/dev/null | json "v['token']"); then
  session POST /auth/sudo "{\"password\":\"$PASSWORD\"}" >/dev/null
  TOKEN=$(session POST /user/tokens "$body" | json "v['token']")
fi
api() {
  curl -fsS -X "$1" -H "Authorization: Bearer $TOKEN" -H "Origin: $BASE" -H 'Content-Type: application/json' \
    ${3:+--data-binary "$3"} "$BASE/api/v1$2"
}

# Absolute: `git -C` changes directory.
GIT_CONFIG_GLOBAL="$(cd "$OUT" && pwd -P)/gitconfig"
if command -v cygpath >/dev/null; then GIT_CONFIG_GLOBAL=$(cygpath -m "$GIT_CONFIG_GLOBAL"); fi
export GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0
git config --global user.name "Load Test"
git config --global user.email "load@example.test"
git config --global credential.helper ""
git config --global init.defaultBranch main
host=${BASE#*://}
scheme=${BASE%%://*}
remote() { printf '%s://%s:%s@%s/%s.git' "$scheme" "$USERNAME" "$TOKEN" "$host" "$1"; }

GROUP=$(api POST /groups '{"name":"Load","path":"load"}' | json "v['namespace_id']")
entries=()
for n in $(seq 1 "$PROJECTS"); do
  path="load/p$n"
  id=$(api POST /projects "{\"name\":\"P$n\",\"path\":\"p$n\",\"namespace_id\":$GROUP,\"visibility\":\"private\"}" | json "v['id']")
  src="$OUT/src-$n"
  rm -rf "$src"
  git init -q "$src"
  for c in $(seq 1 10); do
    for d in src docs tests web; do
      mkdir -p "$src/$d"
      for f in 1 2; do
        head -c 3000 /dev/urandom | od -An -tx1 >"$src/$d/file$f.txt"
      done
    done
    printf '# P%s\n\nrevision %s\n' "$n" "$c" >"$src/README.md"
    git -C "$src" add -A
    git -C "$src" commit -qm "change $c"
  done
  git -C "$src" push -q "$(remote "$path")" HEAD:main
  mrs=()
  for m in $(seq 1 "$MERGE_REQUESTS"); do
    git -C "$src" checkout -q -b "feature-$m" main
    printf 'feature %s\n' "$m" >>"$src/src/file1.txt"
    git -C "$src" commit -qam "feature $m"
    git -C "$src" push -q "$(remote "$path")" "feature-$m"
    git -C "$src" checkout -q main
    mrs+=("$(api POST "/projects/$id/merge_requests" \
      "{\"source_branch\":\"feature-$m\",\"target_branch\":\"main\",\"title\":\"Feature $m\",\"description\":\"Load test change $m\"}" | json "v['iid']")")
  done
  issues=()
  for i in $(seq 1 "$ISSUES"); do
    iid=$(api POST "/projects/$id/issues" \
      "{\"title\":\"Issue $i of P$n\",\"description\":\"Steps to reproduce $i.\\n\\n- [ ] first\\n- [ ] second\"}" | json "v['iid']")
    issues+=("$iid")
    if [[ $i -le 10 ]]; then
      api POST "/projects/$id/issues/$iid/discussions" "{\"body\":\"Comment on issue $i\"}" >/dev/null
    fi
  done
  files=$(cd "$src" && git ls-files | head -n 20 | "$PY" -I -c 'import json,sys; sys.stdout.write(json.dumps(sys.stdin.read().split()))')
  entries+=("{\"id\":$id,\"path\":\"$path\",\"issues\":[$(IFS=,; echo "${issues[*]}")],\"merge_requests\":[$(IFS=,; echo "${mrs[*]}")],\"files\":$files}")
  rm -rf "$src"
  echo "seeded $path" >&2
done

CI=$(api POST /projects "{\"name\":\"CI\",\"path\":\"ci\",\"namespace_id\":$GROUP,\"visibility\":\"private\"}" | json "v['id']")
src="$OUT/src-ci"
rm -rf "$src"
git init -q "$src"
printf 'default:\n  tags: [docker]\nload:\n  image: alpine:3.21\n  script:\n    - sleep 20\n' >"$src/.bigit-ci.yml"
git -C "$src" add -A
git -C "$src" commit -qm "ci"
git -C "$src" push -q -o ci.skip "$(remote load/ci)" HEAD:main
rm -rf "$src"

origin=$BASE
printf '{"base":"%s","origin":"%s","username":"%s","password":"%s","token":"%s","ci_project":%s,"projects":[%s]}\n' \
  "$BASE" "$origin" "$USERNAME" "$PASSWORD" "$TOKEN" "$CI" "$(IFS=,; echo "${entries[*]}")" >"$OUT/config.json"
echo "wrote $OUT/config.json (contains the test credentials; delete it after the run)" >&2

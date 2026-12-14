#!/usr/bin/env bash
# Seeds a throw-away stack for the load test (docs/admin/LOADTEST.md) and writes
# OUT/config.json for the k6 scenarios. Never run it against a production instance.
#
#   deploy/loadtest/seed.sh BASE_URL OUT_DIR
#
# BASE_URL is the server's API origin as reachable from this host (it must equal the
# stack's BIGIT__EXTERNAL_URL, which is the expected Origin). Administrators are created
# with `bigit-admin create-admin` in the `server` service of the Compose project selected by
# COMPOSE_FILE/COMPOSE_PROJECT_NAME.
#
# Sizes (environment; `SCALE=large` sets the values in brackets):
#   PROJECTS        projects, spread over the group `load` and its subgroups (5) [50]
#   SUBGROUPS       subgroups `load/team-N`, each with a nested `sub` group (0) [5]
#   ISSUES          issues per project, each with two group labels (30) [40]
#   COMMENTS        comments on each of the first COMMENTED issues (1) [2]
#   COMMENTED       issues per project that get comments (10) [40]
#   MERGE_REQUESTS  merge requests per project, each with a diff and a discussion (5) [6]
#   BIG_COMMITS     commits of `load/big`, a deep-tree repository; 0 skips it (0) [5000]
#   PIPELINES       pipelines (5 jobs each) created on `load/ci` (0) [30]
#   SEED_USERS      administrators that share the writes: the per-user write limits
#                   (issues 300, comments 600, merge requests 120 per hour) stay in force (1) [10]
#   PARALLEL        projects seeded at once (4) [8]
# The k6 scenarios use the first user's token. Also creates `load/ci`, which has a
# .bigit-ci.yml for the optional pipeline scenario.
set -Eeuo pipefail
umask 077
[[ $# -eq 2 ]] || {
  sed -n '5p' "${BASH_SOURCE[0]}" | sed 's/^# //' >&2
  exit 2
}
BASE=${1%/}
OUT=$2
if [[ ${SCALE:-} == large ]]; then
  : "${PROJECTS:=50}" "${SUBGROUPS:=5}" "${ISSUES:=40}" "${COMMENTS:=2}" "${COMMENTED:=40}"
  : "${MERGE_REQUESTS:=6}" "${BIG_COMMITS:=5000}" "${PIPELINES:=30}" "${SEED_USERS:=10}" "${PARALLEL:=8}"
fi
PROJECTS=${PROJECTS:-5}
SUBGROUPS=${SUBGROUPS:-0}
ISSUES=${ISSUES:-30}
COMMENTS=${COMMENTS:-1}
COMMENTED=${COMMENTED:-10}
MERGE_REQUESTS=${MERGE_REQUESTS:-5}
BIG_COMMITS=${BIG_COMMITS:-0}
PIPELINES=${PIPELINES:-0}
SEED_USERS=${SEED_USERS:-1}
PARALLEL=${PARALLEL:-4}
PY=${PYTHON:-python3}
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)
if command -v cygpath >/dev/null; then HERE=$(cygpath -m "$HERE"); fi
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd -P)
# Native Windows tools (curl, git) need a Windows path under Git Bash.
if command -v cygpath >/dev/null; then OUT=$(cygpath -m "$OUT"); fi
fail() {
  echo "seed: $*" >&2
  exit 1
}

json() { "$PY" -I -c 'import json,sys; v=json.load(sys.stdin); sys.stdout.write(str(eval(sys.argv[1])))' "$1"; }
cookie() { sed -n "s/^[Ss]et-[Cc]ookie: $1=\([^;]*\).*/\1/p" "$2" | tr -d '\r' | tail -n 1; }
# The first integer value of a top-level JSON field (fast path for ids in responses).
field() { grep -o "\"$1\":[0-9]*" | head -n 1 | cut -d: -f2; }

# One administrator with a personal access token per seeding user: name<TAB>password<TAB>token
new_user() {
  local name=$1 password link invite session csrf token expires body id
  password=$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')
  link=$(docker compose exec -T server /usr/local/bin/bigit-admin create-admin --username "$name" --email "$name@example.test")
  invite=${link##*/invite/}
  invite=${invite%%[[:space:]]*}
  curl -fsS -D "$OUT/accept.h" -X POST -H "Origin: $BASE" -H 'Content-Type: application/json' \
    --data-binary "{\"password\":\"$password\"}" "$BASE/api/v1/auth/invitations/$invite/accept" >/dev/null
  session=$(cookie __Host-bigit_session "$OUT/accept.h")
  csrf=$(cookie __Host-bigit_csrf "$OUT/accept.h")
  rm -f "$OUT/accept.h"
  s() {
    curl -fsS -X "$1" -H "Origin: $BASE" -H "Cookie: __Host-bigit_session=$session; __Host-bigit_csrf=$csrf" \
      -H "X-CSRF-Token: $csrf" -H 'Content-Type: application/json' --data-binary "$3" "$BASE/api/v1$2"
  }
  expires=$(date -u -d '+7 days' +%Y-%m-%dT%H:%M:%SZ)
  body="{\"name\":\"load\",\"scopes\":[\"api\",\"read_repository\",\"write_repository\"],\"expires_at\":\"$expires\"}"
  if ! token=$(s POST /user/tokens "$body" 2>/dev/null | json "v['token']"); then
    s POST /auth/sudo "{\"password\":\"$password\"}" >/dev/null
    token=$(s POST /user/tokens "$body" | json "v['token']")
  fi
  [[ $token == bgt_* ]] || fail "no token for $name"
  id=$(curl -fsS -H "Cookie: __Host-bigit_session=$session" "$BASE/api/v1/user" | field id)
  printf '%s\t%s\t%s\t%s\n' "$name" "$password" "$token" "$id"
}

USERS=()
for u in $(seq 1 "$SEED_USERS"); do
  name=load-admin
  [[ $u -gt 1 ]] && name="load-seed-$u"
  user=$(new_user "$name") || fail "user $name"
  USERS+=("$user")
done
IFS=$'\t' read -r USERNAME PASSWORD TOKEN _ <<<"${USERS[0]}"

# api TOKEN METHOD PATH [JSON]
api_as() {
  curl -fsS --retry 3 --retry-connrefused -X "$2" -H "Authorization: Bearer $1" -H 'Content-Type: application/json' \
    ${4:+--data-binary "$4"} "$BASE/api/v1$3"
}
api() { api_as "$TOKEN" "$@"; }

# Absolute: `git -C` changes directory.
GIT_CONFIG_GLOBAL="$OUT/gitconfig"
export GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0
git config --global user.name "Load Test"
git config --global user.email "load@example.test"
git config --global credential.helper ""
git config --global init.defaultBranch main
host=${BASE#*://}
scheme=${BASE%%://*}
remote() { printf '%s://%s:%s@%s/%s.git' "$scheme" "$2" "$3" "$host" "$1"; }

ROOT_GROUP=$(api POST /groups '{"name":"Load","path":"load"}')
GROUP=$(field namespace_id <<<"$ROOT_GROUP")
GROUP_ID=$(field id <<<"$ROOT_GROUP")
# The other seeding users own the group too (administrators see only their own groups).
for user in "${USERS[@]:1}"; do
  IFS=$'\t' read -r _ _ _ uid <<<"$user"
  api POST "/groups/$GROUP_ID/members" "{\"user_id\":$uid,\"access_level\":50}" >/dev/null
done
LABELS=(bug feature frontend backend docs performance "priority::high" "priority::low")
for l in "${LABELS[@]}"; do
  api POST "/groups/$GROUP_ID/labels" "{\"name\":\"$l\",\"color\":\"#336699\"}" >/dev/null
done
# Namespaces for projects: load, load/team-N, load/team-N/sub (nested groups).
NAMESPACES=("$GROUP:load")
for t in $(seq 1 "$SUBGROUPS"); do
  team=$(api POST /groups "{\"name\":\"Team $t\",\"path\":\"team-$t\",\"parent_id\":$GROUP_ID}")
  sub=$(api POST /groups "{\"name\":\"Sub\",\"path\":\"sub\",\"parent_id\":$(field id <<<"$team")}")
  NAMESPACES+=("$(field namespace_id <<<"$team"):load/team-$t" "$(field namespace_id <<<"$sub"):load/team-$t/sub")
done
mkdir -p "$OUT/entries"
rm -f "$OUT"/entries/*.json

seed_project() { # n
  local n=$1 user name password token ns nspath path id src mrs=() issues=() m i c iid labels files
  user=${USERS[$(((n - 1) % ${#USERS[@]}))]}
  IFS=$'\t' read -r name password token _ <<<"$user"
  IFS=: read -r ns nspath <<<"${NAMESPACES[$(((n - 1) % ${#NAMESPACES[@]}))]}"
  path="$nspath/p$n"
  id=$(api_as "$token" POST /projects "{\"name\":\"P$n\",\"path\":\"p$n\",\"namespace_id\":$ns,\"visibility\":\"private\"}" | field id)
  [[ -n $id ]] || fail "project $path"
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
  for m in $(seq 1 "$MERGE_REQUESTS"); do
    git -C "$src" checkout -q -b "feature-$m" main
    for f in src/file1.txt src/file2.txt docs/file1.txt; do
      printf 'feature %s line %s\n' "$m" "$f" >>"$src/$f"
    done
    printf 'pub fn feature_%s() -> u32 {\n    %s\n}\n' "$m" "$m" >"$src/src/feature_$m.rs"
    git -C "$src" add -A
    git -C "$src" commit -qm "feature $m"
    git -C "$src" checkout -q main
  done
  git -C "$src" push -q "$(remote "$path" "$name" "$token")" --all
  for m in $(seq 1 "$MERGE_REQUESTS"); do
    iid=$(api_as "$token" POST "/projects/$id/merge_requests" \
      "{\"source_branch\":\"feature-$m\",\"target_branch\":\"main\",\"title\":\"Feature $m\",\"description\":\"Load test change $m\",\"labels\":[\"feature\"]}" | field iid)
    [[ -n $iid ]] || fail "merge request $m of $path"
    mrs+=("$iid")
    api_as "$token" POST "/projects/$id/merge_requests/$iid/discussions" "{\"body\":\"Review of feature $m\"}" >/dev/null
  done
  for i in $(seq 1 "$ISSUES"); do
    labels="\"${LABELS[$((i % 6))]}\",\"${LABELS[$((6 + i % 2))]}\""
    iid=$(api_as "$token" POST "/projects/$id/issues" \
      "{\"title\":\"Issue $i of P$n\",\"description\":\"Steps to reproduce $i.\\n\\n- [ ] first\\n- [ ] second\",\"labels\":[$labels]}" | field iid)
    [[ -n $iid ]] || fail "issue $i of $path"
    issues+=("$iid")
    if [[ $i -le $COMMENTED ]]; then
      for c in $(seq 1 "$COMMENTS"); do
        api_as "$token" POST "/projects/$id/issues/$iid/discussions" "{\"body\":\"Comment $c on issue $i, see #$(((i % ISSUES) + 1))\"}" >/dev/null
      done
    fi
  done
  files=$(cd "$src" && git ls-files | head -n 20 | "$PY" -I -c 'import json,sys; sys.stdout.write(json.dumps(sys.stdin.read().split()))')
  printf '{"id":%s,"path":"%s","issues":[%s],"merge_requests":[%s],"files":%s}\n' \
    "$id" "$path" "$(IFS=,; echo "${issues[*]}")" "$(IFS=,; echo "${mrs[*]}")" "$files" >"$OUT/entries/$n.json"
  rm -rf "$src"
  echo "seeded $path" >&2
}

pids=()
for n in $(seq 1 "$PROJECTS"); do
  while [[ $(jobs -rp | wc -l) -ge $PARALLEL ]]; do wait -n || fail "a project failed"; done
  seed_project "$n" &
  pids+=($!)
done
for pid in "${pids[@]}"; do wait "$pid" || fail "a project failed"; done

# A repository with a long history and a deep tree (generated with git fast-import).
BIG=null
if [[ $BIG_COMMITS -gt 0 ]]; then
  big=$(api POST /projects "{\"name\":\"Big\",\"path\":\"big\",\"namespace_id\":$GROUP,\"visibility\":\"private\"}" | field id)
  src="$OUT/src-big"
  rm -rf "$src"
  git init -q "$src"
  "$PY" -I "$HERE/history.py" "$BIG_COMMITS" | git -C "$src" fast-import --quiet
  git -C "$src" push -q "$(remote load/big "$USERNAME" "$TOKEN")" main
  deep=$(git -C "$src" ls-tree -r --name-only main | awk -F/ 'NF > max { max = NF; path = $0 } END { print path }')
  BIG=$(printf '{"id":%s,"path":"load/big","deep_file":"%s","deep_dir":"%s"}' "$big" "$deep" "${deep%/*}")
  rm -rf "$src"
  echo "seeded load/big ($BIG_COMMITS commits)" >&2
fi

CI=$(api POST /projects "{\"name\":\"CI\",\"path\":\"ci\",\"namespace_id\":$GROUP,\"visibility\":\"private\"}" | field id)
src="$OUT/src-ci"
rm -rf "$src"
git init -q "$src"
cat >"$src/.bigit-ci.yml" <<'YAML'
default:
  tags: [docker]
stages: [build, test, deploy]
load:
  image: alpine:3.21
  script:
    - sleep 20
lint:
  stage: test
  image: alpine:3.21
  script:
    - "true"
unit:
  stage: test
  image: alpine:3.21
  script:
    - "true"
package:
  stage: deploy
  image: alpine:3.21
  script:
    - "true"
docs:
  stage: deploy
  image: alpine:3.21
  script:
    - "true"
YAML
git -C "$src" add -A
git -C "$src" commit -qm "ci"
git -C "$src" push -q -o ci.skip "$(remote load/ci "$USERNAME" "$TOKEN")" HEAD:main
rm -rf "$src"
PIPELINE_IDS=()
for _ in $(seq 1 "$PIPELINES"); do
  PIPELINE_IDS+=("$(api POST "/projects/$CI/pipeline" '{"ref":"main"}' | field id)")
done

entries=$(cat "$OUT"/entries/*.json | paste -sd, -)
rm -rf "$OUT/entries"
printf '{"base":"%s","origin":"%s","username":"%s","password":"%s","token":"%s","group_id":%s,"ci_project":%s,"pipelines":[%s],"big":%s,"projects":[%s]}\n' \
  "$BASE" "$BASE" "$USERNAME" "$PASSWORD" "$TOKEN" "$GROUP_ID" "$CI" "$(IFS=,; echo "${PIPELINE_IDS[*]}")" "$BIG" "$entries" >"$OUT/config.json"
echo "wrote $OUT/config.json (contains the test credentials; delete it after the run)" >&2

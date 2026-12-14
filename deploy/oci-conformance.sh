#!/usr/bin/env bash
# Run the official OCI distribution-spec conformance suite (pinned) against a running
# BiGit development stack. It provisions a throw-away user, group, project and personal
# access token in the stack's database, builds the suite in a pinned Go container, runs
# all four workflows (pull, push, content discovery, content management) and exits
# non-zero when any test fails.
#
# Usage (from the repository root, stack already up):
#   COMPOSE_FILE=deploy/docker-compose.dev.yml deploy/oci-conformance.sh
# Environment:
#   OCI_ROOT_URL      registry listener (default http://127.0.0.1:5000, the dev port)
#   COMPOSE_FILE / COMPOSE_PROJECT_NAME   select the stack (docker compose conventions)
#   CONFORMANCE_GOOS  OS of the suite binary (default: linux; windows under Git Bash)
set -euo pipefail

SPEC_REPO=https://github.com/opencontainers/distribution-spec
SPEC_COMMIT=a139cc423184af6078077b9b7ee336eddbd03f8f # v1.1.1
GO_IMAGE=golang:1.24-alpine@sha256:8bee1901f1e530bfb4a7850aa7a479d17ae3a18beb6e09064ed54cfd245b7191

root_url=${OCI_ROOT_URL:-http://127.0.0.1:5000}
goos=${CONFORMANCE_GOOS:-}
if [ -z "$goos" ]; then
  case "$(uname -s)" in
    MINGW* | MSYS* | CYGWIN*) goos=windows ;;
    Darwin) goos=darwin ;;
    *) goos=linux ;;
  esac
fi
case "$(uname -m)" in
  aarch64 | arm64) goarch=arm64 ;;
  *) goarch=amd64 ;;
esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# --- Provision a project and a token -------------------------------------------------
suffix=$(od -An -N6 -tx1 /dev/urandom | tr -d ' \n')
user="conformance-$suffix"
group="conformance-$suffix"
secret="bgt_$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n')"
psql() {
  docker compose exec -T postgres psql -U bigit_owner -d bigit -v ON_ERROR_STOP=1 -qAt "$@"
}
psql -v user="$user" -v grp="$group" -v secret="$secret" >/dev/null <<'SQL'
BEGIN;
WITH u AS (
  INSERT INTO users(username,email,name,state) VALUES(:'user',:'user'||'@conformance.test','OCI conformance','active') RETURNING id
), ns AS (
  INSERT INTO namespaces(kind,path,full_path,depth) VALUES('group',:'grp',:'grp',1) RETURNING id
), g AS (
  INSERT INTO groups(namespace_id,name) SELECT id,'OCI conformance' FROM ns RETURNING id,namespace_id
), m AS (
  INSERT INTO members(user_id,source_type,source_id,access_level) SELECT u.id,'group',g.id,50 FROM u,g RETURNING 1
), p AS (
  INSERT INTO projects(namespace_id,name,path,full_path,visibility)
  SELECT namespace_id,'Registry','registry',:'grp'||'/registry','private' FROM g RETURNING id
)
INSERT INTO personal_access_tokens(user_id,name,scopes,expires_at,token_prefix,token_hash)
SELECT u.id,'oci-conformance',ARRAY['write_registry'],now()+interval '1 day',left(:'secret',8),
       sha256(convert_to(:'secret','UTF8'))
FROM u, (SELECT count(*) FROM m) mm, (SELECT count(*) FROM p) pp;
COMMIT;
SQL

# --- Build the pinned suite -------------------------------------------------------------
binary="conformance.test"
[ "$goos" = windows ] && binary="conformance.test.exe"
mount="$work"
# Git Bash: give Docker a Windows path and stop MSYS from rewriting the volume spec.
command -v cygpath >/dev/null && mount=$(cygpath -m "$work")
MSYS_NO_PATHCONV=1 docker run --rm -v "$mount:/out" -e CGO_ENABLED=0 -e GOOS="$goos" -e GOARCH="$goarch" \
  -e GOFLAGS=-mod=mod "$GO_IMAGE" sh -ec "
    apk add --no-cache git >/dev/null
    git init -q /src && cd /src
    git fetch -q --depth 1 $SPEC_REPO $SPEC_COMMIT && git checkout -q FETCH_HEAD
    cd conformance && go test -c -o /out/$binary
  "

# --- Run ---------------------------------------------------------------------------------
export OCI_ROOT_URL="$root_url"
export OCI_NAMESPACE="$group/registry/conformance"
export OCI_CROSSMOUNT_NAMESPACE="$group/registry/crossmount"
export OCI_USERNAME="$user"
export OCI_PASSWORD="$secret"
export OCI_TEST_PULL=1 OCI_TEST_PUSH=1 OCI_TEST_CONTENT_DISCOVERY=1 OCI_TEST_CONTENT_MANAGEMENT=1
# A mount without `from` never searches other repositories (it opens an upload session).
export OCI_AUTOMATIC_CROSSMOUNT=0
# BiGit refuses to delete a blob a manifest still uses.
export OCI_DELETE_MANIFEST_BEFORE_BLOBS=1
export OCI_HIDE_SKIPPED_WORKFLOWS=0 OCI_DEBUG=0
export OCI_REPORT_DIR="${OCI_REPORT_DIR:-$work}"
status=0
(cd "$work" && "./$binary" -test.v) > "$work/output.txt" 2>&1 || status=$?
grep -E '^(Ran|FAIL|ok|PASS)|Passed|Failed|Skipped|\[FAIL\]' "$work/output.txt" || true
if [ "$status" -ne 0 ]; then
  echo "OCI conformance failed (exit $status); last lines:" >&2
  tail -n 80 "$work/output.txt" >&2
fi
# The throw-away token is revoked whatever the outcome.
psql -v secret="$secret" >/dev/null <<'SQL'
UPDATE personal_access_tokens SET revoked_at=now() WHERE token_hash=sha256(convert_to(:'secret','UTF8'));
SQL
exit "$status"

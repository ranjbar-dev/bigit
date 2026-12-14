#!/usr/bin/env bash
# Runs the k6 load test against a throw-away Compose project (docs/admin/LOADTEST.md).
#
#   deploy/loadtest/run.sh PROJECT OUT_DIR [browse|pipelines]
#
# PROJECT is the Compose project (its `internal` network is joined by the k6 container, which
# reaches http://server:8080, http://web:3000 when the web service runs, and the metrics
# listener). OUT_DIR holds config.json from seed.sh and receives summary.json and
# server-metrics.txt. VUS and DURATION are passed to k6.
set -Eeuo pipefail
[[ $# -ge 2 ]] || {
  sed -n '4p' "${BASH_SOURCE[0]}" | sed 's/^# //' >&2
  exit 2
}
PROJECT=$1
OUT=$(cd "$2" && pwd -P)
SCENARIO=${3:-browse}
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)
K6_IMAGE=grafana/k6:2.4.0@sha256:d41bb79cd8de5a7ad619b53570e3712633e8bff0937010a5c6c57a4747e7a276
[[ -f $OUT/config.json ]] || {
  echo "run seed.sh first" >&2
  exit 2
}
web=""
if [[ -n $(docker ps -q --filter "label=com.docker.compose.project=$PROJECT" --filter label=com.docker.compose.service=web) ]]; then
  web="http://web:3000"
fi
mount_path() { if command -v cygpath >/dev/null; then cygpath -m "$1"; else printf '%s' "$1"; fi; }
docker run --rm --network "${PROJECT}_internal" \
  -v "$(mount_path "$OUT"):/load" -v "$(mount_path "$HERE"):/scripts:ro" \
  -e BASE=http://server:8080 -e WEB="$web" -e METRICS=http://server:9464/metrics \
  -e VUS="${VUS:-50}" -e DURATION="${DURATION:-3m}" \
  "$K6_IMAGE" run --quiet "/scripts/$SCENARIO.js"

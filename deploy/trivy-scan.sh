#!/usr/bin/env bash
# Scans images with Trivy and writes a CycloneDX SBOM per image (docs/SECURITY.md §10).
#
#   deploy/trivy-scan.sh OUT_DIR IMAGE...
#
# Each image is saved to a tar file first, so Trivy never gets the Docker socket. Fails when
# an image has a HIGH or CRITICAL vulnerability with a fixed version available, unless
# deploy/trivy/trivyignore.yaml ignores it with a justification. SBOMs go to
# OUT_DIR/<image name>.cdx.json. Exit status: 0 clean, 1 findings or errors, 2 usage.
set -Eeuo pipefail
[[ $# -ge 2 ]] || {
  sed -n '4p' "${BASH_SOURCE[0]}" | sed 's/^# //' >&2
  exit 2
}
TRIVY_IMAGE=aquasec/trivy:latest@sha256:6c905f47039ccead7e05e9c452b9a880e02d5a410d7eb6b70fa71fd9f7f54a36
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
OUT=$1
shift
mkdir -p "$OUT"
host_path() { if command -v cygpath >/dev/null; then cygpath -m "$1"; else printf '%s' "$1"; fi; }
TARS=$(mktemp -d)
trap 'rm -rf -- "$TARS"' EXIT
OUT_HOST=$(host_path "$(cd "$OUT" && pwd -P)")
TARS_HOST=$(host_path "$TARS")
POLICY_HOST=$(host_path "$ROOT/deploy/trivy")

trivy() { # tar-name args...
  docker run --rm -v "$TARS_HOST:/images:ro" -v "$POLICY_HOST:/policy:ro" -v "$OUT_HOST:/out" \
    -v bigit-trivy-cache:/root/.cache "$TRIVY_IMAGE" \
    image --input "/images/$1" --ignorefile /policy/trivyignore.yaml "${@:2}"
}
failed=0
for image in "$@"; do
  name=${image%%:*}
  name=${name##*/}
  docker save -o "$TARS_HOST/$name.tar" "$image"
  echo "::group::$image"
  trivy "$name.tar" --quiet --format cyclonedx --output "/out/$name.cdx.json"
  if ! trivy "$name.tar" --quiet --scanners vuln --severity HIGH,CRITICAL --ignore-unfixed --exit-code 1 --format table; then
    echo "::error::$image has fixable HIGH or CRITICAL vulnerabilities"
    failed=1
  fi
  echo "::endgroup::"
  rm -f -- "$TARS/$name.tar"
done
exit "$failed"

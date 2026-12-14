#!/usr/bin/env bash
# Runs every cargo-fuzz target of the workspace for a bounded time and fails on the first
# crash, timeout or out-of-memory report (libFuzzer exits non-zero and leaves the input in
# fuzz/artifacts/<target>/).
#
#   deploy/fuzz.sh [SECONDS_PER_TARGET]     default 90
#
# Needs Linux, a nightly toolchain (`rustup toolchain install nightly`) and cargo-fuzz.
# The security workflow runs it on every push to master and weekly; see docs/SECURITY.md §10.
set -Eeuo pipefail

SECONDS_PER_TARGET=${1:-90}
[[ $SECONDS_PER_TARGET =~ ^[1-9][0-9]*$ ]] || {
  echo "usage: $0 [SECONDS_PER_TARGET]" >&2
  exit 2
}
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
TOOLCHAIN=${FUZZ_TOOLCHAIN:-nightly}

failed=0
ran=0
while IFS= read -r manifest; do
  crate=$(dirname "$(dirname "$manifest")")
  # Fuzz crates are their own workspaces; start from the workspace lockfile so the fuzzed
  # code is built with the same dependency versions as the release.
  if [[ ! -f "$crate/fuzz/Cargo.lock" ]]; then
    cp "$ROOT/Cargo.lock" "$crate/fuzz/Cargo.lock"
  fi
  while IFS= read -r target; do
    [[ -n $target ]] || continue
    ran=$((ran + 1))
    echo "::group::fuzz ${crate#"$ROOT"/} $target (${SECONDS_PER_TARGET}s)"
    if (cd "$crate" && cargo "+$TOOLCHAIN" fuzz run "$target" -- \
      -max_total_time="$SECONDS_PER_TARGET" -rss_limit_mb=2048 -timeout=10 -print_final_stats=1); then
      echo "::endgroup::"
    else
      echo "::endgroup::"
      echo "::error::fuzz target $target in ${crate#"$ROOT"/} failed; reproducer in $crate/fuzz/artifacts/$target/"
      failed=1
    fi
  done < <(cd "$crate" && cargo "+$TOOLCHAIN" fuzz list)
done < <(find "$ROOT/crates" -path '*/fuzz/Cargo.toml' -not -path '*/target/*' | sort)

[[ $ran -gt 0 ]] || {
  echo "no fuzz targets found" >&2
  exit 1
}
echo "ran $ran fuzz targets"
exit "$failed"

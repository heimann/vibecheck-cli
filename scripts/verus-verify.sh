#!/bin/sh
# Proves one crate with Verus: crates/vibecheck-result by default, or the
# crate directory given as the only argument. Fails unless Verus reports at
# least one verified item and zero errors, so a skipped proof is never a pass.
#
# `--no-cheating` makes Verus reject assume, admit, external_body and
# assume_specification in the crate, so nothing in it is taken on trust.
# `--output-json` adds Verus's own per-function results, printed after the
# marker line below; vibecheck-proof reads them from this log.
set -eu
if ! command -v cargo-verus >/dev/null 2>&1; then
  echo "cargo-verus is not on PATH; install Verus 0.2026.11.22.1ce6a59 (see AGENTS.md)" >&2
  exit 1
fi
root="$(cd "$(dirname "$0")/.." && pwd)"
crate="${1:-crates/vibecheck-result}"
cd "$root/$crate"
log=$(mktemp)
json=$(mktemp)
trap 'rm -f "$log" "$json"' EXIT
status=0
# `focus` proves this crate and trusts vstd, which the Verus release already
# verified; re-verifying vstd took ~100 s of every cold run.
# On a warm cache cargo skips the crate and Verus prints no results, which
# would read as a failure. Touching the crate root (its time, not its bytes)
# makes every run prove it again.
touch src/lib.rs
echo "+ cargo verus focus -- --no-cheating --output-json --time-expanded   (in $crate)"
CARGO_TARGET_DIR="$root/target/verus" cargo verus focus -- --no-cheating --output-json --time-expanded >"$json" 2>"$log" || status=$?
cat "$log"
echo "--- verus --output-json ---"
cat "$json"
echo
echo "--- end verus --output-json ---"
if [ "$status" -ne 0 ]; then
  exit "$status"
fi
# One summary object per crate Verus checked; with `focus`, only this one.
if ! grep -Eq '"success": true' "$json" || ! grep -Eq '"errors": 0[,}]?$' "$json" \
  || ! grep -Eq '"verified": [1-9][0-9]*,' "$json"; then
  echo "verus did not report a clean verification" >&2
  exit 1
fi

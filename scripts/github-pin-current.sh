#!/bin/sh
# The GitHub check (github/vibecheck.yml) installs the vibecheck pinned in
# VIBECHECK_REV, and that version refuses a run record with a field it does
# not know. So the pin must read every record main already writes: this
# fails when the record format (bundle.rs) or the receipt format changed
# between the pin and the code this change is built on.
#
# A change that edits the format itself passes, since its pin cannot name
# itself; the next change then fails until the pin moves to main, which is
# a one-line change this script prints.
set -eu
cd "$(dirname "$0")/.."
pin=$(sed -n 's/^ *VIBECHECK_REV: *\([0-9a-f]\{40\}\) *$/\1/p' github/vibecheck.yml)
if [ -z "$pin" ]; then
  echo "github/vibecheck.yml has no 40-digit VIBECHECK_REV" >&2
  exit 1
fi
if ! git cat-file -e "$pin^{commit}" 2>/dev/null; then
  echo "the pinned vibecheck $pin is not in this repo's history; fetch origin, or move the pin" >&2
  exit 1
fi
base=$(git merge-base HEAD origin/main 2>/dev/null || git rev-parse HEAD^)
if ! git merge-base --is-ancestor "$pin" "$base"; then
  echo "the pinned vibecheck $pin is not on main below $base" >&2
  exit 1
fi
files="crates/vibecheck-core/src/bundle.rs crates/vibecheck-core/src/receipt.rs"
# shellcheck disable=SC2086
changed=$(git log --oneline "$pin..$base" -- $files)
if [ -n "$changed" ]; then
  echo "The record format changed after the vibecheck github/vibecheck.yml pins, so"
  echo "repos using that file would get a red check on runs from today's vibecheck:"
  echo "$changed"
  echo "Fix: set VIBECHECK_REV in github/vibecheck.yml to $(git rev-parse "$base") and land that."
  exit 1
fi
echo "ok: the pinned vibecheck $pin reads the record format main writes ($base)"

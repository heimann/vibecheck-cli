#!/bin/sh
# Claim `gate-holds-under-many-agents` (claims.toml). Kept in its own file so vibecheck can copy it
# onto the old code and see it fail there.
set -u
if ! cargo metadata --no-deps --format-version 1 --locked 2>/dev/null | grep -q '"name":"vibecheck-gate"'; then
  echo "CLAIM-FAILED: this code has no gate, so many agents shipping at once can put a bug or an unapproved edit live"
  exit 1
fi
if ! cargo test -q --locked -p vibecheck-gate-core --lib -- sim::tests; then
  echo "CLAIM-FAILED: many agents shipping at once can put a bug or an unapproved edit live"
  exit 1
fi

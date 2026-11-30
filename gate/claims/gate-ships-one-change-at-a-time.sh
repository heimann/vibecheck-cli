#!/bin/sh
# Claim `gate-ships-one-change-at-a-time` (claims.toml). Kept in its own file so vibecheck can copy it
# onto the old code and see it fail there.
set -u
if ! cargo metadata --no-deps --format-version 1 --locked 2>/dev/null | grep -q '"name":"vibecheck-gate"'; then
  echo "CLAIM-FAILED: this code has no gate, so two changes shipped at once can both go live"
  exit 1
fi
if ! cargo test -q --locked -p vibecheck-gate --test end_to_end -- concurrent_ships_take_turns; then
  echo "CLAIM-FAILED: two changes shipped at once can both go live"
  exit 1
fi

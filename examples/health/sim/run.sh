#!/bin/sh
# Evidence for sim-store-matches-model: 2000 generated sequences of up to 60
# operations against health_core::Store, each checked step by step against a
# plain model, plus every kept failing case. Run from anywhere.
set -eu
cd "$(dirname "$0")/../../.."
exec cargo run -q --locked -p vibecheck-sim -- run \
  --cases 2000 --min-cases 2000 \
  --cover 'read:granted>=20%' --cover 'read:refused-after-revoke>=3%' \
  --cover 'export:age-90-plus>=10%' --cover 'admit:duplicate-refused>=20%' \
  --cover 'grant:unknown-patient>=20%' --cover 'grant:twice>=20%' \
  --cover 'fault:oversized-name>=5%' --cover 'fault:oversized-notes>=5%' \
  --cover 'edge:max-name>=3%' --cover 'edge:max-notes>=3%' \
  --cover 'fault:zip-over-five-digits>=5%' \
  --expect store-matches-model \
  --regressions examples/health/sim/store.sim-regressions.jsonl \
  -- cargo test -q --locked -p health-sim --lib

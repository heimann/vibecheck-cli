#!/bin/sh
# Evidence for the claim that `vibecheck verify` keeps invariants 1 to 6 of
# the spec under every injected fault: 2000 generated simulator seeds, which
# must reach every fault and every ending, plus every kept failing seed.
set -eu
cd "$(dirname "$0")/../.."
cover=""
for f in Crash Interrupt ClockJump OpError PartialWrite DiskFullMidLog Hang Killed \
         SignalExit LogLimit EditsTree RenameFails WorktreeAddFails WorktreeRemoveFails; do
  cover="$cover --cover fault:$f>=1"
done
for e in 0 1 2 3 4 130 crashed; do
  cover="$cover --cover exit:$e>=1"
done
# shellcheck disable=SC2086
exec cargo run -q --locked -p vibecheck-sim -- run \
  --cases 2000 --min-cases 2000 $cover \
  --expect verify-keeps-invariants \
  --regressions simulation/vibecheck.sim-regressions.jsonl \
  -- cargo test -q --locked -p vibecheck-core --lib prop_verify_keeps_its_invariants_under_faults

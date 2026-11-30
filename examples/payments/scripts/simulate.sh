#!/bin/sh
# Runs the ledger simulation and ends the log with `vibecheck-inputs: N`, the
# number of random sequences it ran, as vibecheck's simulation evidence reads it.
set -u
log=$(mktemp)
trap 'rm -f "$log"' EXIT
status=0
mix test test/claims/ledger_simulation_test.exs >"$log" 2>&1 || status=$?
cat "$log"
grep '^vibecheck-inputs: [0-9][0-9]*$' "$log" | tail -n 1
exit "$status"

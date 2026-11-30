#!/bin/sh
# Runs one property file under vibecheck-sim, for one claim's evidence:
#   sh test/properties/run.sh FILE [vibecheck-sim run options...]
# Failing cases kept in FILE's name with _test.exs replaced by
# .sim-regressions.jsonl are replayed on every run; with VIBECHECK_SIM_KEEP=1
# new ones are added there.
# Four schedulers even on a one-CPU machine, so concurrent requests really
# interleave. The database is recreated once, then the file runs (twice: the
# driver reruns it with the same seed to check the inputs repeat).
# Needs vibecheck-sim on PATH: cargo install --path simulation (in vibecheck-cli).
set -eu
cd "$(dirname "$0")/../.."
file=$1
shift
MIX_ENV=test mix do ecto.drop --quiet --force, ecto.create --quiet, ecto.migrate --quiet
# Each property file keeps its failures in a file of its own beside it.
kept="${file%_test.exs}.sim-regressions.jsonl"
exec vibecheck-sim run --regressions "$kept" "$@" \
  -- elixir --erl "+S 4:4" -S mix test --no-deps-check "$file"

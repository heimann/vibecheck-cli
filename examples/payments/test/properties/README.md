# Property claims

Four `prop-` claims in `../../claims.toml`. Each one is backed by a StreamData
property run under `vibecheck-sim`, which records how many cases ran, with
which seed, and which labels they reached, and fails when coverage falls short.
They aim at what the example tests and the ledger simulation miss: amounts at
the exact limits, and many requests at once with some callers killed halfway.

    cargo install --path simulation              # in vibecheck-cli, once
    sh test/properties/run.sh test/properties/concurrent_refunds_test.exs --cases 300

- `money_round_trip`: every amount from 1 to the maximum, in every currency,
  is written and read back unchanged. One decimal place too many, or more than
  the maximum, is refused.
- `refund_boundary`: refunds are aimed at exactly what is left of a charge,
  one unit over, or one unit under. Exactly the rest is accepted; one over is
  refused.
- `concurrent_refunds`: 2 to 8 refunds of one charge at once, some callers
  killed, committed for real on a normal connection pool.
- `concurrent_retries`: 2 to 8 requests with one idempotency key at once,
  through HTTP and the code, with the same or a different amount.

`run.sh` gives the VM 4 schedulers even on a one-CPU machine, so the requests
really interleave. Failing cases kept in `<name>.sim-regressions.jsonl`
are replayed on every run; run with `VIBECHECK_SIM_KEEP=1` to add new ones
there. Never delete a line from those files.

After killed callers, the concurrent properties wait until the database has
no statement left running before they check. A caller killed while its COMMIT
is already on the way is reported dead before the refund lands. Checking
earlier gave false failures in about 1 run in 4 at 1000 cases.
A dead caller's connection can also stay open for over 30 seconds under
heavy load, idle in a transaction or with half a query sent. After 30 seconds
those connections are ended, as one more crash, and the case is labelled
`fault:orphaned-connection`.

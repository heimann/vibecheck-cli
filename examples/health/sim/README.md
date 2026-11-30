# Health store simulation

`sim-store-matches-model` in `../claims.toml`. Each case is a random sequence
of up to 60 operations on `health_core::Store`: admissions with oversized
text, duplicate ids and extreme ids; consents granted, granted twice, revoked,
and given for patients who don't exist; reads with and without consent; and
research exports for any year. A plain model written from the claims'
sentences, not from the code, predicts every answer and the whole audit log
after every step.

    ./examples/health/sim/run.sh

The proofs show the code meets its Verus spec. This checks, on the code cargo
actually builds, that the spec and the sentences say the same thing. Failing
cases kept in `store.sim-regressions.jsonl` are replayed on every run; run
with `VIBECHECK_SIM_KEEP=1` to add new ones there.
Never delete a line from it.

Not covered: the store's size limits (100,000 patients and up), which a
sequence of 60 operations never reaches, and the HTTP service around it.

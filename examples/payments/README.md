# Payments: a sample app verified by its claims

A small Phoenix JSON API that takes card-style charges, refunds them in parts,
handles several currencies, makes retried requests safe with idempotency keys,
and keeps a double-entry ledger of balances. It was built claims first, as a
test of vibecheck: what the app promises lives in `claims.toml`, and every
change to it went through `vibecheck verify`.

What we learned is in [experiment/FINDINGS.md](experiment/FINDINGS.md).

## What it promises (`claims.toml`)

- **refunds-never-exceed-charge**: the refunds of a charge never add up to more
  than the charge, in its own currency, even when several arrive at once.
- **balances-reconcile**: the ledger sums to zero in every currency, every
  balance equals its entries, and a merchant's balance is its charges minus
  its refunds.
- **retry-never-charges-twice**: repeating a charge request with the same
  idempotency key never charges twice, one after another or at the same time.
- **random-traffic-matches-model**: under random sequences of charges, retries,
  conflicting retries and partial refunds in USD, JPY and KWD, every result
  matches a simple model and the books reconcile (a StreamData simulation).
- **refund-list-is-complete**: listing a charge's refunds returns every refund
  of that charge and only those, oldest first.
- **refund-currency-must-match**: a refund request that names a currency other
  than its charge's is refused with `currency_mismatch` (422) and changes
  nothing. Added after the regeneration experiment showed the old code
  silently ignored it.
- **api-errors-have-their-status**: every refusal has its documented status and
  error name (404, 409, 422, 400), including idempotency keys over 255 bytes.

Each claim also has a `[claim.review] mutate` list: the files the reviewer may
break on purpose for it. It names only the code the claim's sentence promises
about, so a break in another claim's code (say, an error code) is judged by
that claim's test, not counted against this one. `depends_on` stays wide.

Each claim's test says `claim violated` on every assertion about the claim.
That is the failure text vibecheck must find when it runs the test on the old
code, so a crash or a compile error never counts as showing the claim.

`lib/payments/audit.ex` recomputes the invariants from raw rows. Tests, the
simulation, and the running app (`GET /api/audit`) all use it.

## API

    POST /api/merchants                      {"name": "Acme"}
    GET  /api/merchants/:id/balances
    POST /api/merchants/:id/charges          {"amount": "12.34", "currency": "USD"}
                                             header Idempotency-Key: <key>, optional
    GET  /api/charges/:id
    POST /api/charges/:id/refunds            {"amount": "1.00"}, optional "currency",
                                             which must be the charge's
    GET  /api/charges/:id/refunds
    GET  /api/audit

Amounts are decimal strings in the currency's major unit. More decimal places
than the currency has are refused, never rounded.

## Running it

Needs Elixir 1.18 on OTP 27 and Postgres on localhost with user and password
`postgres`.

    mix deps.get
    mix test                 # drops and recreates payments_test each run
    sh scripts/simulate.sh   # the simulation alone; PAYMENTS_SIM_RUNS=2000 for more
    mix ecto.setup && mix phx.server

vibecheck reads `claims.toml` only at the root of a git repository, so this
directory is checked as its own repository. To replay the experiment, with
every change and its signed run:

    git clone experiment/payments-experiment.bundle payments-experiment
    cd payments-experiment && git branch -a
    vibecheck validate .vibecheck/out/<commit>/attestation.json --commit <commit>

To check a change of your own, copy this directory into a fresh repository,
commit, and run `vibecheck verify --base main` there.

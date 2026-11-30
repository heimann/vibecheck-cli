ExUnit.start()

# Rows a killed earlier run committed for real would break counts in this one.
Payments.Repo.query!(
  "TRUNCATE ledger_entries, refunds, charges, accounts, merchants RESTART IDENTITY"
)

Ecto.Adapters.SQL.Sandbox.mode(Payments.Repo, :manual)

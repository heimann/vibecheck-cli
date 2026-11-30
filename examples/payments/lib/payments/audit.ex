defmodule Payments.Audit do
  @moduledoc """
  Recomputes the payment invariants from the raw rows. Tests, the simulation
  and the runtime probe all call it, so it reads nothing the code under test
  caches without checking the cache against the rows.
  """
  alias Payments.Repo

  @checks [
    account_kind_known: """
    SELECT id, kind FROM accounts
    WHERE NOT ((kind = 'merchant' AND merchant_id IS NOT NULL)
               OR (kind = 'external' AND merchant_id IS NULL))
    """,
    ledger_sums_to_zero: """
    SELECT currency, SUM(amount)::bigint FROM ledger_entries
    GROUP BY currency HAVING SUM(amount) <> 0
    """,
    balance_matches_entries: """
    SELECT a.id, a.balance, COALESCE(SUM(e.amount), 0)::bigint FROM accounts a
    LEFT JOIN ledger_entries e ON e.account_id = a.id
    GROUP BY a.id HAVING a.balance <> COALESCE(SUM(e.amount), 0)
    """,
    entry_currency_matches_account: """
    SELECT e.id FROM ledger_entries e JOIN accounts a ON a.id = e.account_id
    WHERE e.currency <> a.currency
    """,
    entry_currency_matches_charge: """
    SELECT e.id FROM ledger_entries e JOIN charges c ON c.id = e.charge_id
    WHERE e.currency <> c.currency
    """,
    refunds_within_charge: """
    SELECT c.id, c.amount, COALESCE(SUM(r.amount), 0)::bigint FROM charges c
    LEFT JOIN refunds r ON r.charge_id = c.id
    GROUP BY c.id HAVING COALESCE(SUM(r.amount), 0) > c.amount
    """,
    refunded_amount_matches_refunds: """
    SELECT c.id, c.refunded_amount, COALESCE(SUM(r.amount), 0)::bigint FROM charges c
    LEFT JOIN refunds r ON r.charge_id = c.id
    GROUP BY c.id HAVING c.refunded_amount <> COALESCE(SUM(r.amount), 0)
    """,
    merchant_balance_is_charges_minus_refunds: """
    SELECT a.id, a.balance, (
      COALESCE((SELECT SUM(c.amount) FROM charges c
                WHERE c.merchant_id = a.merchant_id AND c.currency = a.currency), 0)
      - COALESCE((SELECT SUM(r.amount) FROM refunds r JOIN charges c ON c.id = r.charge_id
                  WHERE c.merchant_id = a.merchant_id AND c.currency = a.currency), 0)
    )::bigint
    FROM accounts a WHERE a.kind = 'merchant' AND a.balance <> (
      COALESCE((SELECT SUM(c.amount) FROM charges c
                WHERE c.merchant_id = a.merchant_id AND c.currency = a.currency), 0)
      - COALESCE((SELECT SUM(r.amount) FROM refunds r JOIN charges c ON c.id = r.charge_id
                  WHERE c.merchant_id = a.merchant_id AND c.currency = a.currency), 0))
    """,
    one_charge_per_key: """
    SELECT merchant_id, idempotency_key, COUNT(*) FROM charges
    WHERE idempotency_key IS NOT NULL
    GROUP BY merchant_id, idempotency_key HAVING COUNT(*) > 1
    """
  ]

  def check_names, do: Keyword.keys(@checks)

  @doc "Returns `%{rows: map, violations: [%{check: atom, row: list}]}`."
  def run do
    violations =
      for {name, sql} <- @checks,
          row <- Repo.query!(sql).rows,
          do: %{check: name, row: row}

    %{rows: counts(), violations: violations}
  end

  defp counts do
    %{rows: [[charges, refunds, entries]]} =
      Repo.query!("""
      SELECT (SELECT COUNT(*) FROM charges), (SELECT COUNT(*) FROM refunds),
             (SELECT COUNT(*) FROM ledger_entries)
      """)

    %{charges: charges, refunds: refunds, ledger_entries: entries}
  end
end

defmodule Payments.Claims.ReconcileTest do
  # Claim balances-reconcile: the ledger sums to zero in every currency, every
  # cached balance equals its entries, and a merchant's balance is its charges
  # minus its refunds.
  use Payments.DataCase, async: false
  import Payments.Fixtures
  alias Payments.{Audit, Ledger, Refunds}

  test "charges and refunds in several currencies reconcile" do
    merchant = merchant!()
    usd = charge!(merchant, "19.99", "USD")
    charge!(merchant, "1200", "JPY")
    kwd = charge!(merchant, "0.250", "KWD")
    assert {:ok, _, _} = Refunds.create(usd.id, %{"amount" => "4.99"})
    assert {:ok, _, _} = Refunds.create(kwd.id, %{"amount" => "0.001"})

    assert Ledger.balance(merchant.id, "USD") == 1500, "claim violated: USD balance"
    assert Ledger.balance(merchant.id, "JPY") == 1200, "claim violated: JPY balance"
    assert Ledger.balance(merchant.id, "KWD") == 249, "claim violated: KWD balance"
    assert_audit_clean!()
  end

  test "the audit notices a balance that drifts from its entries" do
    merchant = merchant!()
    charge!(merchant, "3.00", "USD")
    Repo.query!("UPDATE accounts SET balance = balance + 1 WHERE merchant_id = $1", [merchant.id])

    checks = for v <- Audit.run().violations, do: v.check
    assert :balance_matches_entries in checks
    assert :merchant_balance_is_charges_minus_refunds in checks
  end

  test "the audit notices an unbalanced ledger and over-refunded charges" do
    merchant = merchant!()
    charge = charge!(merchant, "3.00", "USD")
    account = Ledger.account!(merchant.id, "merchant", "USD")

    Repo.query!(
      "INSERT INTO ledger_entries (account_id, amount, currency, inserted_at) VALUES ($1, 5, 'USD', now())",
      [account.id]
    )

    Repo.query!(
      "INSERT INTO refunds (charge_id, amount, inserted_at, updated_at) VALUES ($1, 400, now(), now())",
      [charge.id]
    )

    checks = for v <- Audit.run().violations, do: v.check
    assert :ledger_sums_to_zero in checks
    assert :refunds_within_charge in checks
    assert :refunded_amount_matches_refunds in checks
  end
end

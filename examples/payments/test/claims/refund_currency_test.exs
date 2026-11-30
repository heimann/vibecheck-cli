defmodule Payments.Claims.RefundCurrencyTest do
  # Claim refund-currency-must-match: a refund request that names a currency
  # other than its charge's is refused with currency_mismatch and writes
  # nothing. Naming the charge's own currency, in any case, or none, is fine.
  # Assertions about the claim say "claim violated".
  use PaymentsWeb.ConnCase, async: false
  import Payments.Fixtures
  alias Payments.{Charge, Ledger, Refund, Repo}

  test "a refund naming another currency is refused and writes nothing", %{conn: conn} do
    merchant = merchant!()
    charge = charge!(merchant, "1.000", "KWD")

    conn =
      post(conn, ~p"/api/charges/#{charge.id}/refunds", %{
        "amount" => "0.500",
        "currency" => "USD"
      })

    assert conn.status == 422,
           "claim violated: a USD refund of a KWD charge returned #{conn.status}"

    assert json_response(conn, 422)["error"] == "currency_mismatch",
           "claim violated: the error was #{inspect(json_response(conn, 422))}"

    assert Repo.aggregate(Refund, :count) == 0, "claim violated: the refund was written"
    assert Ledger.balance(merchant.id, "KWD") == 1000, "claim violated: the balance moved"
    assert_audit_clean!()
  end

  test "naming the charge's own currency, in any case, or none, is accepted" do
    charge = charge!(merchant!(), "5.00", "EUR")

    for {body, refunded} <- [
          {%{"amount" => "1.00", "currency" => "EUR"}, 100},
          {%{"amount" => "1.00", "currency" => "eur"}, 200},
          {%{"amount" => "1.00"}, 300}
        ] do
      conn = post(build_conn(), ~p"/api/charges/#{charge.id}/refunds", body)
      assert %{"charge" => %{"refunded" => _}} = json_response(conn, 201)
      assert Repo.get!(Charge, charge.id).refunded_amount == refunded
    end
  end
end

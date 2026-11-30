defmodule Payments.Claims.RefundErrorsTest do
  # Claim refund-errors-in-order. Every assertion about it says "claim violated".
  use Payments.DataCase, async: false
  import Payments.Fixtures
  alias Payments.{Charge, LedgerEntry, Refund, Refunds}

  defp rows, do: {Repo.aggregate(Refund, :count), Repo.aggregate(LedgerEntry, :count)}

  test "errors come in a fixed order and write nothing" do
    charge = charge!(merchant!(), "10", "JPY")
    {:ok, _, _} = Refunds.create(charge.id, %{"amount" => "8"})
    before = rows()

    cases = [
      {2_000_000_000, %{"amount" => "abc"}, :charge_not_found},
      {2_000_000_000, %{"amount" => "1"}, :charge_not_found},
      {charge.id, %{"amount" => "1.5"}, :too_many_decimals},
      {charge.id, %{"amount" => "abc", "currency" => "USD"}, :invalid_amount},
      {charge.id, %{"amount" => "0"}, :invalid_amount},
      {charge.id, %{"amount" => 1}, :invalid_amount},
      {charge.id, %{}, :invalid_amount},
      {charge.id, %{amount: "1"}, :invalid_amount},
      {charge.id, %{"amount" => "1000000000001"}, :amount_too_large},
      {charge.id, %{"amount" => "10000000000000"}, :invalid_amount},
      {charge.id, %{"amount" => "3"}, :exceeds_charge},
      {charge.id, %{"amount" => "3", "currency" => "USD"}, :exceeds_charge}
    ]

    for {id, params, reason} <- cases do
      result = Refunds.create(id, params)

      assert result == {:error, reason},
             "claim violated: #{inspect(params)} returned #{inspect(result)}, not #{inspect(reason)}"
    end

    assert rows() == before, "claim violated: a refused refund wrote rows"
    assert Repo.get!(Charge, charge.id).refunded_amount == 8, "claim violated: refunded_amount moved"
  end
end

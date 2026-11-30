defmodule Payments.Claims.RefundFieldsTest do
  # Claim refund-reads-only-its-amount. Every assertion about it says "claim violated".
  use Payments.DataCase, async: false
  import Payments.Fixtures
  alias Payments.{Charge, Refund, Refunds}


  test "a refund is read only from its amount, in the charge's currency" do
    charge = charge!(merchant!(), "1.000", "KWD")
    other = charge!(merchant!(), "5.00", "USD")

    for {params, minor} <- [
          {%{"amount" => "0.100", "currency" => "USD"}, 100},
          {%{"amount" => "0.1", "currency" => "kwd"}, 100},
          {%{"amount" => "0.010", "currency" => "JPY", "note" => "x"}, 10},
          {%{"amount" => "0.001", "charge_id" => other.id}, 1}
        ] do
      result = Refunds.create(charge.id, params)

      assert match?({:ok, %Refund{amount: ^minor}, %Charge{currency: "KWD"}}, result),
             "claim violated: #{inspect(params)} returned #{inspect(result)}"
    end

    assert Repo.get!(Charge, other.id).refunded_amount == 0,
           "claim violated: a charge_id field refunded another charge"

    assert_audit_clean!()
  end
end

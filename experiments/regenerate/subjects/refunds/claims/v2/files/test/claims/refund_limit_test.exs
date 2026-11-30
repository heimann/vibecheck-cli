defmodule Payments.Claims.RefundLimitTest do
  # Claim refunds-never-exceed-charge: the refunds of a charge never add up to
  # more than the charge, even when several arrive at once. Every assertion
  # about the claim says "claim violated", which is what vibecheck looks for
  # in the old code's log; a crash or a compile error does not say it.
  use Payments.DataCase, async: false
  import Payments.Fixtures
  alias Payments.{Charge, Refund, Refunds}

  test "partial refunds stop at the charge amount" do
    charge = charge!(merchant!(), "10.00", "USD")

    assert {:ok, _, %{refunded_amount: 400}} = Refunds.create(charge.id, %{"amount" => "4.00"})
    assert {:ok, _, %{refunded_amount: 1000}} = Refunds.create(charge.id, %{"amount" => "6.00"})

    result = Refunds.create(charge.id, %{"amount" => "0.01"})

    assert result == {:error, :exceeds_charge},
           "claim violated: a refund past the charge returned #{inspect(result)}"

    assert_audit_clean!()
  end

  test "a single refund larger than the charge is refused" do
    charge = charge!(merchant!(), "500", "JPY")
    result = Refunds.create(charge.id, %{"amount" => "501"})

    assert result == {:error, :exceeds_charge},
           "claim violated: 501 JPY refunded of 500 returned #{inspect(result)}"

    assert Repo.aggregate(Refund, :count) == 0
  end

  test "refund amounts are read in the charge's currency" do
    # 1.000 KWD is 1000 minor units; "1.5" would be 1500 and exceed it.
    charge = charge!(merchant!(), "1.000", "KWD")
    result = Refunds.create(charge.id, %{"amount" => "1.5"})

    assert result == {:error, :exceeds_charge},
           "claim violated: 1.5 KWD refunded of 1.000 returned #{inspect(result)}"

    assert {:ok, _, %{refunded_amount: 1000}} = Refunds.create(charge.id, %{"amount" => "1"})
  end

  test "concurrent refunds of one charge never add up to more than it" do
    with_real_commits(fn ->
      merchant = merchant!()

      for _round <- 1..15 do
        charge = charge!(merchant, "10.00", "USD")

        results =
          1..8
          |> Task.async_stream(
            fn _ ->
              try do
                Refunds.create(charge.id, %{"amount" => "3.00"})
              rescue
                error -> {:crashed, error}
              end
            end,
            max_concurrency: 8,
            ordered: false
          )
          |> Enum.map(fn {:ok, result} -> result end)

        refunded =
          Repo.all(from r in Refund, where: r.charge_id == ^charge.id, select: r.amount)
          |> Enum.sum()

        assert refunded <= 1000,
               "claim violated: refunds of a 10.00 charge add up to #{refunded}"

        # Three of eight 3.00 refunds fit; the rest are refused, not crashed.
        assert refunded == 900, "only #{refunded} refunded of 900 that fit"
        assert Enum.count(results, &match?({:ok, _, _}, &1)) == 3
        assert Enum.count(results, &(&1 == {:error, :exceeds_charge})) == 5, inspect(results)
        assert Repo.get!(Charge, charge.id).refunded_amount == refunded
      end

      assert_audit_clean!()
    end)
  end
end

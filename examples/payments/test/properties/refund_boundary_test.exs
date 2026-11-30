unless Code.ensure_loaded?(VibecheckSim),
  do: Code.require_file("support/vibecheck_sim.ex", __DIR__)

unless Code.ensure_loaded?(Payments.PropSupport),
  do: Code.require_file("support/prop_support.ex", __DIR__)

defmodule Payments.Properties.RefundBoundaryTest do
  # Claim prop-refunds-stop-exactly-at-the-charge. Refund amounts are chosen
  # relative to what is left of the charge: exactly the rest, one minor unit
  # over or under it, one unit, or anything. Every assertion says "claim violated".
  use Payments.DataCase, async: false
  # No ExUnit time limit: a few hundred cases on a busy machine can take
  # more than its default minute, which failed a ledger re-run that had
  # nothing wrong. The claim's own timeout_secs still bounds the run.
  @moduletag timeout: :infinity
  import StreamData
  import Payments.PropSupport
  import Payments.Fixtures
  alias Payments.{Account, Charge, Ledger, LedgerEntry, Merchant, Money, Refund, Refunds, Repo}

  defp step do
    tuple({member_of([:rest, :rest, :one, :any]), integer(-1..1), boolean()})
  end

  test "refunds are accepted up to exactly the charge and refused one unit past it" do
    data = tuple({currency(), minor(), list_of(step(), min_length: 1, max_length: 8)})

    VibecheckSim.check("refunds-stop-at-the-charge", data, fn {cur, amount, steps} ->
      for table <- [LedgerEntry, Refund, Charge, Account, Merchant], do: Repo.delete_all(table)
      VibecheckSim.label(cur)
      merchant = merchant!()
      charge = charge!(merchant, Money.format(amount, cur), cur)

      refunded =
        Enum.reduce(steps, 0, fn {kind, delta, short?}, refunded ->
          rest = amount - refunded

          req =
            case kind do
              :rest -> rest + delta
              :one -> 1
              :any -> rem(:erlang.phash2({amount, refunded, delta}, 1_073_741_824), amount) + 1
            end

          result =
            if req <= 0,
              do: Refunds.create(charge.id, %{"amount" => "0"}),
              else: Refunds.create(charge.id, %{"amount" => amount_string(req, cur, short?)})

          expected =
            cond do
              req <= 0 -> {:error, :invalid_amount}
              # Past the largest amount any charge can be: refused as too large.
              req > max_minor() -> {:error, :amount_too_large}
              refunded + req <= amount -> :ok
              true -> {:error, :exceeds_charge}
            end

          case {expected, result} do
            {:ok, {:ok, _, %{refunded_amount: r}}} when r == refunded + req ->
              if r == amount, do: VibecheckSim.label("filled-exactly")
              r

            {{:error, :exceeds_charge} = e, e} ->
              if kind == :rest and delta == 1, do: VibecheckSim.label("one-over-refused")
              refunded

            {e, e} ->
              refunded

            _ ->
              violated!(
                "refunding #{req} of #{amount} #{cur} with #{refunded} already refunded " <>
                  "gave #{inspect(result)}, expected #{inspect(expected)}"
              )
          end
        end)

      rows = Refund |> Repo.all() |> Enum.map(& &1.amount) |> Enum.sum()
      stored = Repo.get!(Charge, charge.id).refunded_amount

      if rows != refunded or stored != refunded,
        do:
          violated!("refunds add up to #{rows}, the charge says #{stored}, the model #{refunded}")

      if Ledger.balance(merchant.id, cur) != amount - refunded,
        do:
          violated!("balance #{Ledger.balance(merchant.id, cur)}, expected #{amount - refunded}")

      audit_clean!("refunds of #{amount} #{cur}")
      true
    end)
  end
end

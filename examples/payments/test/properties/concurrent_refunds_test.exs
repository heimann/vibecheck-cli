unless Code.ensure_loaded?(VibecheckSim),
  do: Code.require_file("support/vibecheck_sim.ex", __DIR__)

unless Code.ensure_loaded?(Payments.PropSupport),
  do: Code.require_file("support/prop_support.ex", __DIR__)

defmodule Payments.Properties.ConcurrentRefundsTest do
  # Claim prop-concurrent-refunds-hold. Several refunds of one charge at the
  # same time, committed for real, with some callers killed halfway. Run it
  # with several schedulers (test/properties/run.sh passes +S 4:4): on one,
  # the race this guards against never happens. Every assertion says
  # "claim violated".
  use ExUnit.Case, async: false
  # No ExUnit time limit: a few hundred cases on a busy machine can take
  # more than its default minute, which failed a ledger re-run that had
  # nothing wrong. The claim's own timeout_secs still bounds the run.
  @moduletag timeout: :infinity
  import StreamData
  import Payments.PropSupport
  import Payments.Fixtures
  alias Payments.{Charge, Ledger, Money, Refund, Refunds, Repo}
  import Ecto.Query

  # A request: how big a share of the charge it asks for, and whether it is
  # killed, and after how many milliseconds.
  defp request do
    tuple({integer(1..4), frequency([{4, constant(nil)}, {1, integer(0..5)}])})
  end

  test "concurrent refunds never add up to more than the charge, even when callers die" do
    real_commits()
    data = tuple({currency(), minor(2000), list_of(request(), min_length: 2, max_length: 8)})

    VibecheckSim.check("concurrent-refunds-hold", data, fn {cur, amount, reqs} ->
      empty_tables!()
      VibecheckSim.label(cur)
      merchant = merchant!()
      charge = charge!(merchant, Money.format(amount, cur), cur)

      # Shares of 1/4 to 4/4 of the charge, at least one minor unit each.
      asks = Enum.map(reqs, fn {share, _} -> max(div(amount * share, 4), 1) end)

      results =
        reqs
        |> Enum.zip(asks)
        |> Enum.map(fn {{_, kill}, ask} ->
          if kill, do: VibecheckSim.label("fault:killed")
          {fn -> Refunds.create(charge.id, %{"amount" => Money.format(ask, cur)}) end, kill}
        end)
        |> at_once()

      if settle!(), do: VibecheckSim.label("landed-after-caller-died")

      for {r, ask} <- Enum.zip(results, asks) do
        case r do
          {:ok, _, _} -> :ok
          {:error, :exceeds_charge} -> :ok
          :killed -> :ok
          other -> violated!("a refund of #{ask} of #{amount} #{cur} gave #{inspect(other)}")
        end
      end

      ok = for {{:ok, refund, _}, _} <- Enum.zip(results, asks), do: refund.id
      refused = Enum.count(results, &(&1 == {:error, :exceeds_charge}))
      if ok != [] and refused > 0, do: VibecheckSim.label("contended")

      rows = Repo.all(from r in Refund, where: r.charge_id == ^charge.id)
      total = rows |> Enum.map(& &1.amount) |> Enum.sum()
      if total == amount, do: VibecheckSim.label("filled-exactly")

      if total > amount,
        do: violated!("refunds of a #{amount} #{cur} charge add up to #{total}: #{inspect(asks)}")

      missing = ok -- Enum.map(rows, & &1.id)

      if missing != [],
        do: violated!("refunds #{inspect(missing)} were reported done but are not stored")

      stored = Repo.get!(Charge, charge.id).refunded_amount

      if stored != total,
        do: violated!("the charge says #{stored} refunded, its refunds add up to #{total}")

      if Ledger.balance(merchant.id, cur) != amount - total,
        do: violated!("balance #{Ledger.balance(merchant.id, cur)}, expected #{amount - total}")

      audit_clean!("concurrent refunds #{inspect(asks)} of #{amount} #{cur}")
      true
    end)
  end
end

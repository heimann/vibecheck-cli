# Runs generated sequences of charges, refunds and refund listings against
# whatever Payments.Refunds is compiled in, and writes one JSON line per
# sequence: every call's result and the rows left afterwards. regen.py runs it
# once with the original and once with the new code and compares the lines.
#
# Ids are renamed c1, c2, ... and r1, r2, ... in the order they appear, so two
# runs compare equal even though the database hands out different ids. Each
# sequence runs in its own sandbox transaction, rolled back afterwards.
# Concurrent refunds are not generated: their order is not deterministic, and
# the refunds-never-exceed-charge claim tests them directly.

defmodule Payments.RegenCompareTest do
  use ExUnit.Case, async: false
  import Ecto.Query
  alias Ecto.Adapters.SQL.Sandbox
  alias Payments.{Account, Audit, Charge, Charges, LedgerEntry, Merchant, Money, Refund, Refunds, Repo}

  @charge_amounts %{
    "USD" => [1, 100, 1000, 1999, 500],
    "EUR" => [250, 1000],
    "GBP" => [1, 7777],
    "JPY" => [1, 500, 1200],
    "KWD" => [1, 250, 1000, 12345]
  }

  @odd_strings [
    "0", "0.00", "-1", "-0.01", "+1", " 1", "1 ", "1.", ".5", "1e2", "1,00", "١", "", "abc",
    "0001", "00.01", "1000000000000", "10000000000000", "99999999999999", "1.0000", "1_000", "0x10",
    "NaN", "1.5.0", "\n1"
  ]

  @odd_values [nil, 1, 100, 1.0, :one, ["1"], %{}]

  @tag timeout: :infinity
  test "compare" do
    n = String.to_integer(System.get_env("REGEN_N", "2000"))
    {:ok, out} = File.open(System.fetch_env!("REGEN_OUT"), [:write, :utf8])

    for i <- 0..(n - 1) do
      :rand.seed(:exsss, {i + 1, 7, 11})
      ops = gen_case()
      pid = Sandbox.start_owner!(Repo, shared: true)

      result =
        try do
          run_case(ops)
        after
          Sandbox.stop_owner(pid)
        end

      IO.write(out, Jason.encode!(%{index: i, input: inspect(ops, limit: :infinity), result: result}) <> "\n")
    end

    IO.write(out, Jason.encode!(%{inputs: n}) <> "\n")
    File.close(out)
  end

  # --- generating a sequence ------------------------------------------------

  defp pick(list), do: Enum.at(list, :rand.uniform(length(list)) - 1)
  defp chance(percent), do: :rand.uniform(100) <= percent

  defp gen_case do
    charges =
      for _ <- 1..:rand.uniform(3) do
        currency = pick(Map.keys(@charge_amounts))
        {currency, pick(@charge_amounts[currency])}
      end

    ops = for {currency, minor} <- charges, do: {:charge, Money.format(minor, currency), currency}
    steps = for _ <- 1..:rand.uniform(7), do: gen_step(charges)
    ops ++ steps
  end

  defp gen_step(charges) do
    index = :rand.uniform(length(charges)) - 1
    {currency, total} = Enum.at(charges, index)
    target = if chance(4), do: :unknown, else: index

    case :rand.uniform(10) do
      1 -> {:list, target}
      _ -> {:refund, target, gen_params(currency, total)}
    end
  end

  defp gen_params(currency, total) do
    amount =
      cond do
        chance(12) -> pick(@odd_strings)
        chance(5) -> pick(@odd_values)
        chance(10) -> wrong_decimals(currency, gen_minor(total))
        true -> Money.format(gen_minor(total), currency)
      end

    case :rand.uniform(30) do
      1 -> %{}
      2 -> %{amount: amount}
      3 -> %{"amount" => amount, "currency" => pick(["USD", "JPY", "KWD"])}
      4 -> %{"amount" => amount, "charge_id" => 1}
      _ -> %{"amount" => amount}
    end
  end

  defp gen_minor(total) do
    case :rand.uniform(8) do
      1 -> total
      2 -> total + 1
      3 -> max(total - 1, 1)
      4 -> max(div(total, 2), 1)
      5 -> 1
      6 -> max(div(total, 3), 1)
      _ -> :rand.uniform(total + 2)
    end
  end

  # The right amount written with one decimal place too many or too few.
  defp wrong_decimals(currency, minor) do
    s = Money.format(minor, currency)

    case Money.exponent(currency) do
      0 -> s <> pick([".0", ".5"])
      _ -> if chance(50), do: s <> "0", else: String.slice(s, 0..-2//1)
    end
  end

  # --- running it -----------------------------------------------------------

  defp run_case(ops) do
    merchant = Repo.insert!(%Merchant{name: "Acme"})
    labels = :ets.new(:labels, [:set, :private])

    results =
      Enum.reduce(ops, {[], []}, fn op, {charge_ids, acc} ->
        {charge_ids, result} = run_op(op, merchant, charge_ids, labels)
        {charge_ids, [result | acc]}
      end)
      |> elem(1)
      |> Enum.reverse()

    state = state(merchant, labels)
    :ets.delete(labels)
    %{calls: results, after: state}
  end

  defp run_op({:charge, amount, currency}, merchant, charge_ids, labels) do
    {:ok, charge, :created} = Charges.create(merchant.id, %{"amount" => amount, "currency" => currency})
    {charge_ids ++ [charge.id], ["charge", label(labels, :c, charge.id)]}
  end

  defp run_op({:refund, target, params}, _merchant, charge_ids, labels) do
    id = charge_id(target, charge_ids)
    {charge_ids, ["refund" | capture(fn -> Refunds.create(id, params) end, labels)]}
  end

  defp run_op({:list, target}, _merchant, charge_ids, labels) do
    id = charge_id(target, charge_ids)
    {charge_ids, ["list" | capture(fn -> Refunds.list(id) end, labels)]}
  end

  defp charge_id(:unknown, _), do: 2_000_000_000
  defp charge_id(index, ids), do: Enum.at(ids, index)

  # Each call runs in its own transaction (a savepoint in the sandbox), so a
  # raise that aborts it cannot poison the rest of the sequence. A transaction
  # the code opens inside this one is nested; when it rolls back, this one is
  # rolled back too, which loses nothing: a rolled-back call wrote nothing.
  defp capture(fun, labels) do
    key = {:regen_result, make_ref()}

    try do
      Repo.transaction(fn -> Process.put(key, fun.()) end)
      normalize(Process.delete(key), labels)
    rescue
      e -> ["raise", inspect(e.__struct__)]
    catch
      kind, _ -> ["raise", inspect(kind)]
    end
  end

  defp normalize({:ok, %Refund{} = r, %Charge{} = c}, labels),
    do: ["ok", refund_view(r, labels), charge_view(c, labels)]

  defp normalize({:error, reason}, _labels), do: ["error", inspect(reason)]

  defp normalize(list, labels) when is_list(list) do
    ["value", Enum.map(list, fn
      %Refund{} = r -> refund_view(r, labels)
      other -> inspect(other)
    end)]
  end

  defp normalize(other, _labels), do: ["value", inspect(other)]

  defp refund_view(r, labels), do: [label(labels, :r, r.id), label(labels, :c, r.charge_id), r.amount]

  defp charge_view(c, labels),
    do: [label(labels, :c, c.id), c.amount, c.currency, c.refunded_amount]

  defp label(_labels, _kind, nil), do: nil

  defp label(labels, kind, id) do
    case :ets.lookup(labels, {kind, id}) do
      [{_, l}] ->
        l

      [] ->
        n = :ets.info(labels, :size) + 1
        l = "#{kind}#{n}"
        :ets.insert(labels, {{kind, id}, l})
        l
    end
  end

  # Every row the sequence left, so a difference in side effects shows even
  # when every call returned the same thing.
  defp state(merchant, labels) do
    charges =
      Repo.all(from c in Charge, where: c.merchant_id == ^merchant.id, order_by: c.id)
      |> Enum.map(&charge_view(&1, labels))

    charge_ids = Repo.all(from c in Charge, where: c.merchant_id == ^merchant.id, select: c.id)

    refunds =
      Repo.all(from r in Refund, where: r.charge_id in ^charge_ids, order_by: r.id)
      |> Enum.map(&refund_view(&1, labels))

    entries =
      Repo.all(
        from e in LedgerEntry,
          join: a in Account,
          on: a.id == e.account_id,
          where: a.merchant_id == ^merchant.id or is_nil(a.merchant_id),
          where: e.charge_id in ^charge_ids,
          order_by: e.id,
          select: {a.kind, e.currency, e.amount, e.charge_id, e.refund_id}
      )
      |> Enum.map(fn {kind, cur, amount, c, r} ->
        [kind, cur, amount, label(labels, :c, c), label(labels, :r, r)]
      end)

    balances =
      Repo.all(
        from a in Account,
          where: a.merchant_id == ^merchant.id,
          order_by: [a.kind, a.currency],
          select: [a.kind, a.currency, a.balance]
      )

    violations = for v <- Audit.run().violations, do: Atom.to_string(v.check)
    %{charges: charges, refunds: refunds, entries: entries, balances: balances, audit: Enum.uniq(violations)}
  end
end

defmodule Payments.Claims.LedgerSimulationTest do
  # Simulation evidence for all three claims. Random sequences of charges,
  # retries (same key, same body), conflicting retries (same key, new body),
  # partial refunds and over-refunds, across currencies with 0, 2 and 3 minor
  # digits. A plain model predicts every result; after each sequence the
  # results must match the model and the audit must be clean.
  #
  # The last line of output is `vibecheck-inputs: N`, the number of sequences
  # run, which the evidence contract reads as the input count.
  use Payments.DataCase, async: false
  use ExUnitProperties
  import Payments.Fixtures
  alias Payments.{Charges, Ledger, Money, Refunds}

  @runs String.to_integer(System.get_env("PAYMENTS_SIM_RUNS", "200"))
  @currencies ["USD", "JPY", "KWD"]

  defp op do
    one_of([
      tuple({constant(:charge), integer(0..3), integer(1..5000), member_of(@currencies)}),
      tuple({constant(:retry), integer(0..3), integer(1..5000), member_of(@currencies)}),
      tuple({constant(:refund), integer(0..20), integer(1..6000)}),
      # Refunds of exactly what is left, plus or minus a little, to probe the limit.
      tuple({constant(:refund_rest), integer(0..20), integer(-2..2)})
    ])
  end

  test "random sequences match the model and keep the books clean" do
    counter = :counters.new(1, [])

    check all(
            ops <- list_of(op(), min_length: 1, max_length: 40),
            max_runs: @runs
          ) do
      :counters.add(counter, 1, 1)
      run_sequence(ops)
    end

    IO.puts("vibecheck-inputs: #{:counters.get(counter, 1)}")
  end

  defp run_sequence(ops) do
    # Each sequence starts from empty tables, including while shrinking. (An
    # outer transaction would not do: a refused refund rolls back its own
    # transaction, which Ecto turns into rolling back the outer one.)
    for table <- ~w(ledger_entries refunds charges accounts merchants),
        do: Repo.query!("DELETE FROM #{table}")

    merchant = merchant!()

    model =
      Enum.reduce(ops, %{charges: [], keys: %{}, balances: %{}}, fn op, model ->
        step(op, merchant, model)
      end)

    for currency <- @currencies do
      assert Ledger.balance(merchant.id, currency) == Map.get(model.balances, currency, 0),
             "claim violated: #{currency} balance differs from the model"
    end

    assert_audit_clean!()
  end

  # A :retry of a key already used repeats that request exactly, so replays
  # are exercised; a :charge that reuses a key with another body is a
  # conflicting retry.
  defp step({:retry, key_n, minor, currency}, merchant, model) do
    case Map.fetch(model.keys, "k#{key_n}") do
      {:ok, {_id, first_minor, first_currency}} ->
        step({:charge, key_n, first_minor, first_currency}, merchant, model)

      :error ->
        step({:charge, key_n, minor, currency}, merchant, model)
    end
  end

  defp step({:charge, key_n, minor, currency}, merchant, model) do
    key = "k#{key_n}"
    amount = Money.format(minor, currency)
    result = Charges.create(merchant.id, %{"amount" => amount, "currency" => currency}, key)

    case Map.fetch(model.keys, key) do
      :error ->
        assert {:ok, charge, :created} = result
        assert charge.amount == minor

        %{
          model
          | charges:
              model.charges ++ [%{id: charge.id, amount: minor, currency: currency, refunded: 0}],
            keys: Map.put(model.keys, key, {charge.id, minor, currency}),
            balances: Map.update(model.balances, currency, minor, &(&1 + minor))
        }

      {:ok, {id, ^minor, ^currency}} ->
        assert match?({:ok, %{id: ^id}, :replayed}, result),
               "claim violated: a retry of charge #{id} returned #{inspect(result)}"

        model

      {:ok, _other_body} ->
        assert result == {:error, :idempotency_conflict},
               "claim violated: a reused key with a new body returned #{inspect(result)}"

        model
    end
  end

  defp step({:refund_rest, index, delta}, merchant, model) do
    case Enum.at(model.charges, index) do
      nil ->
        model

      charge ->
        step({:refund, index, max(charge.amount - charge.refunded + delta, 1)}, merchant, model)
    end
  end

  defp step({:refund, index, minor}, _merchant, model) do
    case Enum.at(model.charges, index) do
      nil ->
        model

      charge ->
        amount = Money.format(minor, charge.currency)
        result = Refunds.create(charge.id, %{"amount" => amount})

        if charge.refunded + minor <= charge.amount do
          assert {:ok, _, %{refunded_amount: refunded}} = result
          assert refunded == charge.refunded + minor

          %{
            model
            | charges: List.replace_at(model.charges, index, %{charge | refunded: refunded}),
              balances: Map.update!(model.balances, charge.currency, &(&1 - minor))
          }
        else
          assert result == {:error, :exceeds_charge},
                 "claim violated: a refund past the charge returned #{inspect(result)}"

          model
        end
    end
  end
end

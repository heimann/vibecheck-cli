unless Code.ensure_loaded?(VibecheckSim),
  do: Code.require_file("support/vibecheck_sim.ex", __DIR__)

unless Code.ensure_loaded?(Payments.PropSupport),
  do: Code.require_file("support/prop_support.ex", __DIR__)

defmodule Payments.Properties.ConcurrentRetriesTest do
  # Claim prop-concurrent-retries-charge-once. Several requests with one
  # idempotency key at the same time, some with a different amount, some
  # through the HTTP API and some through Charges.create, some killed
  # halfway, all committed for real. Every assertion says "claim violated".
  use ExUnit.Case, async: false
  # No ExUnit time limit: a few hundred cases on a busy machine can take
  # more than its default minute, which failed a ledger re-run that had
  # nothing wrong. The claim's own timeout_secs still bounds the run.
  @moduletag timeout: :infinity
  import StreamData
  import Payments.PropSupport
  import Payments.Fixtures
  alias Payments.{Charge, Charges, Ledger, Money, Repo}
  import Ecto.Query

  # A request: same body or a different amount, HTTP or a function call,
  # and whether it is killed, after how many milliseconds.
  defp request do
    tuple(
      {frequency([{3, constant(:same)}, {1, constant(:other)}]), member_of([:http, :call]),
       frequency([{5, constant(nil)}, {1, integer(0..5)}])}
    )
  end

  defp send_request(:call, merchant, amount, cur, key) do
    case Charges.create(merchant.id, %{"amount" => amount, "currency" => cur}, key) do
      {:ok, charge, _} -> {:ok, charge.id}
      {:error, reason} -> {:error, reason}
    end
  end

  defp send_request(:http, merchant, amount, cur, key) do
    conn =
      Phoenix.ConnTest.build_conn()
      |> Plug.Conn.put_req_header("idempotency-key", key)
      |> Phoenix.ConnTest.dispatch(
        PaymentsWeb.Endpoint,
        :post,
        "/api/merchants/#{merchant.id}/charges",
        %{
          "amount" => amount,
          "currency" => cur
        }
      )

    body = Jason.decode!(conn.resp_body)

    case conn.status do
      s when s in [200, 201] -> {:ok, body["id"]}
      _ -> {:error, String.to_atom(body["error"])}
    end
  end

  test "concurrent retries with one key make exactly one charge" do
    real_commits()
    data = tuple({currency(), minor(100_000), list_of(request(), min_length: 2, max_length: 8)})

    VibecheckSim.check("concurrent-retries-charge-once", data, fn {cur, amount, reqs} ->
      empty_tables!()
      VibecheckSim.label(cur)
      merchant = merchant!()
      key = "key-#{amount}-#{length(reqs)}"

      body = fn
        :same -> amount
        :other -> amount + 1
      end

      results =
        reqs
        |> Enum.map(fn {which, via, kill} ->
          VibecheckSim.label("via:#{via}")
          if kill, do: VibecheckSim.label("fault:killed")
          m = Money.format(body.(which), cur)
          {fn -> send_request(via, merchant, m, cur, key) end, kill}
        end)
        |> at_once()

      if settle!(), do: VibecheckSim.label("landed-after-caller-died")

      charges = Repo.all(from c in Charge, where: c.merchant_id == ^merchant.id)

      if Enum.uniq(Enum.map(reqs, &elem(&1, 0))) |> length() == 2,
        do: VibecheckSim.label("mixed-bodies")

      case charges do
        [] ->
          if Enum.any?(results, &match?({:ok, _}, &1)),
            do: violated!("a request was answered with a charge, but none is stored")

        [c] ->
          winner = if c.amount == amount, do: :same, else: :other

          for {{which, via, _}, r} <- Enum.zip(reqs, results), r not in [:killed] do
            ok? = r == {:ok, c.id}
            conflict? = r == {:error, :idempotency_conflict}

            unless (which == winner and ok?) or (which != winner and conflict?),
              do:
                violated!(
                  "a #{which} request by #{via}, when the #{winner} body was charged, gave #{inspect(r)}"
                )
          end

          if Enum.count(results, &(&1 == {:ok, c.id})) > 1, do: VibecheckSim.label("raced")

          if Ledger.balance(merchant.id, cur) != c.amount,
            do:
              violated!(
                "balance #{Ledger.balance(merchant.id, cur)} after one charge of #{c.amount}"
              )

        many ->
          violated!(
            "#{length(many)} charges for one key: #{inspect(Enum.map(many, & &1.amount))}"
          )
      end

      audit_clean!("retries with one key")
      true
    end)
  end
end

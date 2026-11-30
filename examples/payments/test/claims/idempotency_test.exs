defmodule Payments.Claims.IdempotencyTest do
  # Claim retry-never-charges-twice: repeating a charge request with the same
  # idempotency key never moves money twice, through the API or the context,
  # one after another or at the same time. Assertions about the claim say
  # "claim violated".
  use PaymentsWeb.ConnCase, async: false
  import Payments.Fixtures
  alias Payments.{Charge, Charges, Ledger, Repo}

  test "a retry with the same key returns the first charge", %{conn: conn} do
    merchant = merchant!()
    body = %{"amount" => "25.00", "currency" => "EUR"}
    path = ~p"/api/merchants/#{merchant.id}/charges"

    first = conn |> put_req_header("idempotency-key", "order-1") |> post(path, body)
    retry = build_conn() |> put_req_header("idempotency-key", "order-1") |> post(path, body)

    assert %{"id" => id} = json_response(first, 201)
    count = Repo.aggregate(Charge, :count)
    assert count == 1, "claim violated: a retry made #{count} charges"
    assert Ledger.balance(merchant.id, "EUR") == 2500, "claim violated: the retry moved money"
    assert %{"id" => ^id} = json_response(retry, 200)
    assert get_resp_header(retry, "idempotent-replayed") == ["true"]
    assert_audit_clean!()
  end

  test "the same key with a different amount is refused, not charged", %{conn: conn} do
    merchant = merchant!()
    path = ~p"/api/merchants/#{merchant.id}/charges"

    conn
    |> put_req_header("idempotency-key", "k")
    |> post(path, %{"amount" => "5.00", "currency" => "USD"})

    conflict =
      build_conn()
      |> put_req_header("idempotency-key", "k")
      |> post(path, %{"amount" => "6.00", "currency" => "USD"})

    assert Ledger.balance(merchant.id, "USD") == 500,
           "claim violated: a reused key with a new amount was charged"

    assert json_response(conflict, 409) == %{"error" => "idempotency_conflict"}
  end

  test "keys are scoped to the merchant" do
    a = merchant!("A")
    b = merchant!("B")
    charge!(a, "1.00", "USD", "same")
    charge!(b, "1.00", "USD", "same")
    assert Repo.aggregate(Charge, :count) == 2
  end

  test "requests without a key are separate charges" do
    merchant = merchant!()
    charge!(merchant, "1.00", "USD")
    charge!(merchant, "1.00", "USD")
    assert Ledger.balance(merchant.id, "USD") == 200
  end

  test "concurrent retries with one key create one charge" do
    with_real_commits(fn ->
      merchant = merchant!()

      for round <- 1..10 do
        results =
          1..8
          |> Task.async_stream(
            fn _ ->
              Charges.create(merchant.id, %{"amount" => "2.00", "currency" => "USD"}, "r#{round}")
            end,
            max_concurrency: 8
          )
          |> Enum.map(fn {:ok, result} -> result end)

        ids = for {:ok, charge, _} <- results, uniq: true, do: charge.id
        assert length(ids) <= 1, "claim violated: round #{round} made charges #{inspect(ids)}"

        # Every retry gets the one charge back; an error is wrong too, since
        # the client would think the payment failed.
        assert [{:ok, %{id: id}, _} | _] = results

        assert Enum.all?(results, &match?({:ok, %{id: ^id}, _}, &1)),
               "round #{round} got #{inspect(results)}"
      end

      balance = Ledger.balance(merchant.id, "USD")
      assert balance == 2000, "claim violated: 10 keys charged #{balance}"
      assert_audit_clean!()
    end)
  end
end

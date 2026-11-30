defmodule Payments.Claims.ApiErrorsTest do
  # Claim api-errors-have-their-status: every refusal the API gives has its
  # documented HTTP status and error name. Assertions about the claim say
  # "claim violated".
  use PaymentsWeb.ConnCase, async: false
  import Payments.Fixtures

  defp expect(conn, status, error) do
    body = Jason.decode!(conn.resp_body)

    assert {conn.status, body["error"]} == {status, error},
           "claim violated: expected #{status} #{error}, got #{conn.status} #{inspect(body)}"
  end

  test "each refusal has its status and name" do
    merchant = merchant!()
    charge = charge!(merchant, "1.00", "USD")
    charges = ~p"/api/merchants/#{merchant.id}/charges"
    refunds = ~p"/api/charges/#{charge.id}/refunds"

    build_conn() |> get(~p"/api/charges/999999") |> expect(404, "charge_not_found")

    build_conn()
    |> post(~p"/api/merchants/999999/charges", %{"amount" => "1.00", "currency" => "USD"})
    |> expect(404, "merchant_not_found")

    build_conn()
    |> put_req_header("idempotency-key", "k")
    |> post(charges, %{"amount" => "1.00", "currency" => "USD"})

    build_conn()
    |> put_req_header("idempotency-key", "k")
    |> post(charges, %{"amount" => "2.00", "currency" => "USD"})
    |> expect(409, "idempotency_conflict")

    build_conn() |> post(refunds, %{"amount" => "1.01"}) |> expect(422, "exceeds_charge")

    build_conn()
    |> post(refunds, %{"amount" => "0.50", "currency" => "EUR"})
    |> expect(422, "currency_mismatch")

    build_conn() |> post(refunds, %{"amount" => "0.001"}) |> expect(400, "too_many_decimals")
    build_conn() |> post(~p"/api/merchants", %{}) |> expect(400, "invalid_name")

    for key <- ["", String.duplicate("k", 256)] do
      build_conn()
      |> put_req_header("idempotency-key", key)
      |> post(charges, %{"amount" => "1.00", "currency" => "USD"})
      |> expect(400, "invalid_idempotency_key")
    end

    longest =
      build_conn()
      |> put_req_header("idempotency-key", String.duplicate("k", 255))
      |> post(charges, %{"amount" => "1.00", "currency" => "USD"})

    assert longest.status == 201, "claim violated: a 255-byte key got #{longest.status}"
  end
end

defmodule PaymentsWeb.ChargeController do
  use PaymentsWeb, :controller
  alias Payments.Charges
  alias PaymentsWeb.{ApiErrors, ChargeJSON}

  def create(conn, %{"merchant_id" => merchant_id} = params) do
    key = conn |> get_req_header("idempotency-key") |> List.first()

    case Charges.create(String.to_integer(merchant_id), params, key) do
      {:ok, charge, :created} ->
        conn |> put_status(201) |> json(ChargeJSON.render(charge))

      {:ok, charge, :replayed} ->
        conn |> put_resp_header("idempotent-replayed", "true") |> json(ChargeJSON.render(charge))

      {:error, reason} ->
        ApiErrors.send_error(conn, reason)
    end
  end
end

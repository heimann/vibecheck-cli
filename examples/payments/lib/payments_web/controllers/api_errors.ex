defmodule PaymentsWeb.ApiErrors do
  @moduledoc "Every refusal the API gives: a 4xx status and a named error."
  import Plug.Conn
  import Phoenix.Controller, only: [json: 2]

  @statuses %{
    charge_not_found: 404,
    merchant_not_found: 404,
    idempotency_conflict: 409,
    exceeds_charge: 422,
    currency_mismatch: 422
  }

  def send_error(conn, reason) do
    conn |> put_status(Map.get(@statuses, reason, 400)) |> json(%{error: reason})
  end
end

defmodule PaymentsWeb.RefundController do
  use PaymentsWeb, :controller
  alias Payments.{Money, Refunds}
  alias PaymentsWeb.{ApiErrors, ChargeJSON}

  def create(conn, %{"charge_id" => charge_id} = params) do
    case Refunds.create(String.to_integer(charge_id), params) do
      {:ok, refund, charge} ->
        conn
        |> put_status(201)
        |> json(%{
          id: refund.id,
          charge_id: charge.id,
          amount: Money.format(refund.amount, charge.currency),
          currency: charge.currency,
          charge: ChargeJSON.render(charge)
        })

      {:error, reason} ->
        ApiErrors.send_error(conn, reason)
    end
  end
end
